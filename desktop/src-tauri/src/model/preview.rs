//! 只识别 Optimized 的两个字段。预览识别器不决定成功，完整对象仍由 serde 校验。
use super::Optimized;
const INVALID: &str = "模型结果格式不正确，请重试";
const MAX_RESULT: usize = 2 * 1024 * 1024;

#[derive(Default, Clone, Copy)]
enum State {
    #[default]
    Start,
    Key,
    InKey,
    Colon,
    Value,
    InText,
    Question,
    InQuestion,
    AfterQuestion,
    AfterValue,
    End,
}

/// 保留单一解析位置。每个字节只进入一次预览识别器，避免对长前缀反复反序列化。
#[derive(Default)]
pub(super) struct Preview {
    raw: String,
    state: State,
    key: String,
    escape: String,
    seen_text: bool,
    seen_questions: bool,
    text: String,
}

impl Preview {
    /// 完整转义序列交给 serde_json 解码，高代理项必须等低代理项到达。
    fn unescape(&mut self, ch: char) -> Result<Option<char>, String> {
        self.escape.push(ch);
        let bytes = self.escape.as_bytes();
        if bytes.len() < 2 || (bytes[1] == b'u' && bytes.len() < 6) {
            return Ok(None);
        }
        if bytes[1] == b'u' {
            let first = self.escape.get(2..6).ok_or(INVALID)?;
            let code = u16::from_str_radix(first, 16).map_err(|_| INVALID)?;
            if (0xd800..=0xdbff).contains(&code) && bytes.len() < 12 {
                return Ok(None);
            }
        }
        let decoded: char =
            serde_json::from_str(&format!("\"{}\"", self.escape)).map_err(|_| INVALID)?;
        self.escape.clear();
        Ok(Some(decoded))
    }

    /// 返回本次新增长度对应的已解码正文，不暴露字段名、待确认项或半个字符。
    pub(super) fn push(&mut self, chunk: &str) -> Result<&str, String> {
        use State::*;
        if self.raw.len() + chunk.len() > MAX_RESULT {
            return Err("模型响应过长，请缩短输入后重试".into());
        }
        self.raw.push_str(chunk);
        let offset = self.text.len();
        for ch in chunk.chars() {
            if matches!(self.state, InText | InKey | InQuestion) {
                let c = if ch == '\\' || !self.escape.is_empty() {
                    let Some(decoded) = self.unescape(ch)? else {
                        continue;
                    };
                    decoded
                } else if ch == '"' {
                    self.state = match self.state {
                        InKey => Colon,
                        InText => AfterValue,
                        _ => AfterQuestion,
                    };
                    continue;
                } else if ch < ' ' {
                    return Err(INVALID.into());
                } else {
                    ch
                };
                match self.state {
                    InKey => self.key.push(c),
                    InText if c == '\0' => return Err(INVALID.into()),
                    InText => self.text.push(c),
                    _ => {}
                }
                continue;
            }
            self.state = match (self.state, ch) {
                (_, ' ' | '\n' | '\t' | '\r') => continue,
                (Start, '{') => Key,
                (Key, '"') => {
                    self.key.clear();
                    InKey
                }
                (Colon, ':') => Value,
                (Value, '"') if self.key == "optimized_text" && !self.seen_text => {
                    self.seen_text = true;
                    InText
                }
                (Value, '[') if self.key == "questions" && !self.seen_questions => {
                    self.seen_questions = true;
                    Question
                }
                (Question, '"') => InQuestion,
                (AfterQuestion, ',') => Question,
                (Question | AfterQuestion, ']') => AfterValue,
                (AfterValue, ',') => Key,
                (AfterValue, '}') => End,
                _ => return Err(INVALID.into()),
            }
        }
        Ok(&self.text[offset..])
    }

    /// DeepSeek 只返回增量；严格反序列化原始对象，避免先转 Value 吞掉重复键。
    pub(super) fn finish(&self) -> Result<Optimized, String> {
        super::parse_result(&self.raw)
    }

    /// OpenAI 终态包含完整对象，不能用终态悄悄改写已经展示的前缀。
    pub(super) fn check(&self, value: Optimized) -> Result<Optimized, String> {
        if value.optimized_text.starts_with(&self.text) {
            Ok(value)
        } else {
            Err("模型返回的正文不一致，请重试".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_only_decoded_top_level_text_across_all_boundaries() {
        let raw = r#"{"questions":["\"optimized_text\":\"伪正文\"","问？"],"optimized_\u0074ext":"中文🌳\n\"\\\t\uD83D\uDE00最后"}"#;
        let mut p = Preview::default();
        let mut shown = String::new();
        for ch in raw.chars() {
            shown.push_str(p.push(&ch.to_string()).unwrap());
        }
        assert_eq!(shown, "中文🌳\n\"\\\t😀最后");
        assert_eq!(p.finish().unwrap().optimized_text, shown);
        assert!(
            p.check(Optimized {
                optimized_text: "不同终态".into(),
                questions: vec![]
            })
            .is_err()
        );
    }

    #[test]
    fn rejects_invalid_or_ambiguous_objects() {
        for raw in [
            r#"{"questions":[{"optimized_text":"伪正文"}],"optimized_text":"甲"}"#,
            r#"{"optimized_text":"甲","optimized_text":"乙","questions":[]}"#,
            r#"{"optimized_text":"甲","questions":[],"questions":[]}"#,
            r#"{"optimized_text":"\ud800","questions":[]}"#,
            r#"{"optimized_text":"\u0000","questions":[]}"#,
            r#"{"optimized_text":" ","questions":[]}"#,
            r#"{"optimized_text":"甲","questions":[],}"#,
            r#"{"optimized_text":"甲","questions":[42]}"#,
        ] {
            let mut p = Preview::default();
            assert!(p.push(raw).is_err() || p.finish().is_err());
        }
    }

    #[test]
    fn long_stream_keeps_only_bounded_buffers() {
        let mut p = Preview::default();
        p.push(r#"{"optimized_text":""#).unwrap();
        for _ in 0..5000 {
            assert_eq!(p.push("中文").unwrap(), "中文");
        }
        p.push(r#"","questions":[]}"#).unwrap();
        assert_eq!(p.finish().unwrap().optimized_text.len(), 30000);
        assert!(p.push(&"a".repeat(MAX_RESULT)).is_err());
    }
}
