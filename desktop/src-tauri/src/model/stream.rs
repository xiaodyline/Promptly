//! SSE 只在行结束时解码 UTF-8。两个提供商共用传输与预览，终态各自校验。
use super::{Optimized, Provider, parse_response, preview::Preview};
use serde_json::Value;

const MAX_FRAME: usize = 4 * 1024 * 1024;
const MAX_STREAM: usize = 16 * 1024 * 1024;
const INVALID: &str = "模型响应格式不正确，请重试";
pub(super) const INTERRUPTED: &str = "模型响应中断，请重试";

/// 一次请求独占，分离 TCP 分块、SSE 事件和文字增量三种边界。
pub(super) struct Decoder {
    provider: Provider,
    bytes: usize,
    line: Vec<u8>,
    data: String,
    cr: bool,
    part: Option<(u64, u64)>,
    stopped: bool,
    preview: Preview,
}

impl Decoder {
    pub(super) fn new(provider: Provider) -> Self {
        Self {
            provider,
            bytes: 0,
            line: vec![],
            data: String::new(),
            cr: false,
            part: None,
            stopped: false,
            preview: Preview::default(),
        }
    }

    /// 注释、空心跳及非 data 行不进入 JSON。尾部不能靠 EOF 猜测完成。
    pub(super) fn push(
        &mut self,
        chunk: &[u8],
        progress: &mut impl FnMut(&str),
    ) -> Result<Option<Optimized>, String> {
        self.bytes = self.bytes.saturating_add(chunk.len());
        if self.bytes > MAX_STREAM {
            return Err("模型响应过长，请重试".into());
        }
        for &byte in chunk {
            let skip = self.cr && byte == b'\n';
            self.cr = byte == b'\r';
            if skip {
                continue;
            }
            if byte != b'\n' && byte != b'\r' {
                if self.line.len() + self.data.len() >= MAX_FRAME {
                    return Err("模型响应分片过长，请重试".into());
                }
                self.line.push(byte);
                continue;
            }
            if self.line.is_empty() {
                if !self.data.is_empty() {
                    let data = std::mem::take(&mut self.data);
                    if let Some(value) = self.event(data.trim(), progress)? {
                        return Ok(Some(value));
                    }
                }
            } else {
                let line = std::str::from_utf8(&self.line).map_err(|_| INVALID)?;
                if let Some(data) = line.trim_start_matches('\u{feff}').strip_prefix("data:") {
                    self.data.push_str(data.strip_prefix(' ').unwrap_or(data));
                    self.data.push('\n');
                }
                self.line.clear();
            }
        }
        Ok(None)
    }

    fn event(
        &mut self,
        data: &str,
        progress: &mut impl FnMut(&str),
    ) -> Result<Option<Optimized>, String> {
        if data.is_empty() {
            return Ok(None);
        }
        if data == "[DONE]" {
            return if self.provider == Provider::DeepSeek && self.stopped {
                self.preview.finish().map(Some)
            } else {
                Err(INTERRUPTED.into())
            };
        }
        let event: Value = serde_json::from_str(data).map_err(|_| INVALID)?;
        if !event["error"].is_null() {
            return Err("模型服务返回错误，请重试".into());
        }
        let text = match self.provider {
            Provider::OpenAI => match event["type"].as_str().ok_or(INVALID)? {
                "response.output_text.delta" => {
                    // 只允许一份结构化结果。不同消息或内容片段不能拼成一个对象。
                    let key = (
                        event["output_index"].as_u64().ok_or(INVALID)?,
                        event["content_index"].as_u64().ok_or(INVALID)?,
                    );
                    if *self.part.get_or_insert(key) != key {
                        return Err(INVALID.into());
                    }
                    event["delta"].as_str().ok_or(INVALID)?
                }
                "response.completed" => {
                    let final_response = &event["response"];
                    // 仅显式实测任务读取计数，不向应用事件或历史写入服务端响应。
                    #[cfg(test)]
                    super::readme_eval::capture(&final_response["usage"]);
                    if let Some((i, j)) = self.part {
                        let item = &final_response["output"][i as usize];
                        if item["type"] != "message"
                            || item["content"][j as usize]["type"] != "output_text"
                        {
                            return Err(INVALID.into());
                        }
                    }
                    return self
                        .preview
                        .check(parse_response(final_response)?)
                        .map(Some);
                }
                "response.refusal.delta" | "response.refusal.done" => {
                    return Err("模型拒绝处理该请求".into());
                }
                "response.failed" | "response.incomplete" | "error" => {
                    return Err(INTERRUPTED.into());
                }
                _ => return Ok(None),
            },
            Provider::DeepSeek => {
                let choices = event["choices"].as_array().ok_or(INVALID)?;
                if choices.is_empty() && !event["usage"].is_null() {
                    return Ok(None);
                }
                if choices.len() != 1 || choices[0]["index"] != 0 || self.stopped {
                    return Err(INVALID.into());
                }
                let choice = &choices[0];
                let delta = &choice["delta"];
                if !delta["refusal"].is_null() || !delta["tool_calls"].is_null() {
                    return Err("模型未返回可用的正文".into());
                }
                if !choice["finish_reason"].is_null() {
                    if choice["finish_reason"] != "stop" {
                        return Err("模型响应未完成，请重试".into());
                    }
                    self.stopped = true;
                }
                // 思考、角色和用量均不用于预览或历史。
                if delta["content"].is_null() {
                    return Ok(None);
                }
                delta["content"].as_str().ok_or(INVALID)?
            }
        };
        let added = self.preview.push(text)?;
        if !added.is_empty() {
            progress(added);
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn frame(value: Value) -> String {
        format!("data: {value}\r\n\r\n")
    }
    fn make_stream(provider: Provider) -> String {
        let raw = r#"{"questions":["另问"],"optimized_text":"你好\uD83D\uDE42世界"}"#;
        stream_for(provider, raw)
    }

    /// 同一份样例结果逐字符封装成两种服务的事件，推理占位符必须与正文隔离。
    fn stream_for(provider: Provider, raw: &str) -> String {
        let mut stream = String::from(": ping\r\n\r\n");
        if provider == Provider::OpenAI {
            stream +=
                &frame(json!({"type":"response.reasoning_summary_text.delta","delta":"不要展示"}));
            for part in raw.chars() {
                stream += &frame(
                    json!({"type":"response.output_text.delta","output_index":1,"content_index":0,"delta":part.to_string()}),
                );
            }
            stream += &frame(json!({"type":"response.output_text.done","text":raw}));
            stream += &frame(
                json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"reasoning"},{"type":"message","content":[{"type":"output_text","text":raw}]}]}}),
            );
        } else {
            stream += "data: {\"choices\":\ndata: [{\"index\":0,\"delta\":{\"reasoning_content\":\"不要展示\"}}]}\n\n";
            for part in raw.chars() {
                stream +=
                    &frame(json!({"choices":[{"index":0,"delta":{"content":part.to_string()}}]}));
            }
            stream += &frame(json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}));
            stream += "data: [DONE]\n\n";
        }
        stream
    }

    #[test]
    fn replay_both_modes_and_protocols_for_all_cases() {
        use crate::model::{Effort, payload};
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../../evaluation/cases.json")).unwrap();
        let mut events = include_str!("../../../evaluation/runs/intent-v4.jsonl")
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap());
        let start = events.next().unwrap();
        assert_eq!(start["event"], "run_started");
        assert_eq!(cases.len(), 13);
        assert_eq!(start["case_count"], cases.len());
        for case in cases {
            for mode in ["concise", "enhance"] {
                let request = events.next().unwrap();
                let response = events.next().unwrap();
                assert_eq!(request["event"], "request_started");
                assert_eq!(response["event"], "request_completed");
                assert_eq!(request["input"], case["input"]);
                for event in [&request, &response] {
                    assert_eq!(event["id"], case["id"]);
                    assert_eq!(event["mode"], mode);
                }
                // 旧记录只用于检查请求原文、正文和追问的传输保真度，不能衡量新模型的生成质量。
                let input = case["input"].as_str().unwrap();
                let expected: Optimized =
                    serde_json::from_value(response["result"].clone()).unwrap();
                for p in [Provider::OpenAI, Provider::DeepSeek] {
                    let body = payload(p, Effort::Medium, p.models()[0], input, mode).unwrap();
                    let items = if p == Provider::OpenAI {
                        "input"
                    } else {
                        "messages"
                    };
                    let data: Value =
                        serde_json::from_str(body[items][1]["content"].as_str().unwrap()).unwrap();
                    assert_eq!(data, json!({"original_request": input}));
                    assert_eq!(body["stream"], true);
                    let raw = stream_for(p, &response["result"].to_string());
                    let mut decoder = Decoder::new(p);
                    let mut shown = String::new();
                    let result = raw
                        .as_bytes()
                        .chunks(7)
                        .find_map(|part| decoder.push(part, &mut |s| shown.push_str(s)).unwrap())
                        .unwrap();
                    assert_eq!(result, expected);
                    assert_eq!(shown, expected.optimized_text);
                }
            }
        }
        assert_eq!(events.next().unwrap()["event"], "run_completed");
        assert!(events.next().is_none());
    }

    /// 同时切开 UTF-8 字节和事件，核对预览与最终交付的原始标点。
    #[test]
    fn punctuation_roundtrip() {
        for text in [
            "一个水平",
            "「等等……」",
            "const copy = [...items];",
            "原文......",
        ] {
            let body = json!({"optimized_text":text,"questions":["具体指什么？"]});
            for provider in [Provider::OpenAI, Provider::DeepSeek] {
                let stream = stream_for(provider, &body.to_string());
                let mut decoder = Decoder::new(provider);
                let mut shown = String::new();
                let value = stream
                    .as_bytes()
                    .chunks(1)
                    .find_map(|chunk| decoder.push(chunk, &mut |s| shown.push_str(s)).unwrap())
                    .unwrap();
                assert_eq!(shown, text);
                assert_eq!(value.optimized_text, text);
                assert_eq!(value.questions, ["具体指什么？"]);
            }
        }
    }

    #[test]
    fn both_protocols_handle_byte_splits_and_combined_frames() {
        for p in [Provider::OpenAI, Provider::DeepSeek] {
            let raw = make_stream(p);
            for size in [1, 2, 3, 7, 83, raw.len()] {
                let mut decoder = Decoder::new(p);
                let mut shown = String::new();
                let value = raw
                    .as_bytes()
                    .chunks(size)
                    .find_map(|chunk| decoder.push(chunk, &mut |s| shown.push_str(s)).unwrap())
                    .unwrap();
                assert_eq!(shown, "你好🙂世界");
                assert_eq!(shown, value.optimized_text);
                assert_eq!(value.questions, ["另问"]);
            }
        }
    }

    #[test]
    fn rejects_partial_refused_oversized_and_invalid_streams() {
        for p in [Provider::OpenAI, Provider::DeepSeek] {
            let input = make_stream(p);
            let mut decoder = Decoder::new(p);
            let end = input.rfind("data:").unwrap();
            assert!(
                decoder
                    .push(&input.as_bytes()[..end], &mut |_| {})
                    .unwrap()
                    .is_none()
            );
            assert!(decoder.push(&[b'd', 0xff, b'\n'], &mut |_| {}).is_err());
            assert!(
                Decoder::new(p)
                    .push(b"data: [DONE]\n\n", &mut |_| {})
                    .is_err()
            );
            assert!(
                Decoder::new(p)
                    .push(&vec![b'x'; MAX_FRAME + 1], &mut |_| {})
                    .is_err()
            );
        }
        for kind in [
            "response.refusal.delta",
            "response.failed",
            "response.incomplete",
            "error",
        ] {
            let input = frame(json!({"type":kind}));
            assert!(
                Decoder::new(Provider::OpenAI)
                    .push(input.as_bytes(), &mut |_| {})
                    .is_err()
            );
        }
        let input = frame(json!({"choices":[{"index":0,"finish_reason":"length","delta":{}}]}));
        assert!(
            Decoder::new(Provider::DeepSeek)
                .push(input.as_bytes(), &mut |_| {})
                .is_err()
        );
    }
}
