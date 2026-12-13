//! README 专用实测。只接受已审核的两条项目样例，复用正式流式请求。
use super::*;
use std::cell::RefCell;
use std::io::Write;

const MODEL: &str = "gpt-6-luna";
const PAIRS: [(&str, &str); 2] = [("typo-01", "concise"), ("concise-01", "concise")];
// 以十亿美元分之一为单位。2026-12-13 标准短上下文，每百万输入/命中/输出为 $0.10/$0.01/$0.50。
const MAX_CALL: u64 = 272000 * 100 + 8192 * 500;
tokio::task_local! { static USAGE: RefCell<Option<Value>>; }

/// 只在当前实测任务内接收计数，其他并行测试无此局部变量。
pub(super) fn capture(value: &Value) {
    let _ = USAGE.try_with(|slot| slot.replace(Some(value.clone())));
}

/// 推理 token 已计入总输出，不重复收费。缺失字段不得以零代替。
fn cost(v: &Value) -> Result<(u64, Value), String> {
    let input = v["input_tokens"].as_u64().ok_or("缺输入")?;
    let cached = v["input_tokens_details"]["cached_tokens"]
        .as_u64()
        .ok_or("缺缓存")?;
    let output = v["output_tokens"].as_u64().ok_or("缺输出")?;
    if cached > input || input >= 272000 || output > 8192 {
        return Err("超出核价范围".into());
    }
    Ok((
        (input - cached) * 100 + cached * 10 + output * 500,
        json!({"input":input,"cached":cached,"output":output}),
    ))
}

/// 串行核算，每次预留整次最坏成本，任一步失败都阻止后续发送。
async fn run<F, Fut>(budget: u64, mut ask: F, out: &mut impl Write) -> Result<u64, String>
where
    F: FnMut(Value) -> Fut,
    Fut: std::future::Future<Output = Result<(Optimized, Value), String>>,
{
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../../evaluation/cases.json")).unwrap();
    let mut total = 0;
    for (id, mode) in PAIRS {
        if total + MAX_CALL >= budget {
            return Err("剩余预算不足".into());
        }
        let input = cases
            .iter()
            .find(|v| v["id"] == id)
            .and_then(|v| v["input"].as_str())
            .ok_or("案例缺失")?;
        let body = payload(Provider::OpenAI, Effort::Medium, MODEL, input, mode)?;
        if body["max_output_tokens"] != 8192 || body.to_string().len() > 16000 {
            return Err("请求超出预审范围".into());
        }
        let (answer, usage) = ask(body).await?;
        let (fee, counts) = cost(&usage)?;
        total += fee;
        writeln!(out,"{}",json!({"model":MODEL,"effort":"medium","id":id,"mode":mode,"input":input,"result":answer,"usage":counts,"nano_usd":fee})).map_err(|_|"无法记录实测")?;
    }
    Ok(total / 2)
}

#[tokio::test]
#[ignore = "仅经授权后手动运行，需先核对价格和预算"]
async fn live_readme() {
    use crate::credentials::{CredentialStore, WindowsCredentials};
    assert_eq!(std::env::var("PROMPTLY_LIVE_EVAL").as_deref(), Ok("1"));
    let budget = std::env::var("PROMPTLY_NANO_USD")
        .unwrap()
        .parse::<u64>()
        .unwrap()
        .min(100_000_000);
    let key = WindowsCredentials::default()
        .read()
        .unwrap()
        .expect("尚未配置 OpenAI");
    let mut out =
        std::fs::File::create_new(std::env::var_os("PROMPTLY_LIVE_EVAL_OUTPUT").unwrap()).unwrap();
    let mean = run(
        budget,
        |body| {
            USAGE.scope(RefCell::new(None), async {
                let p = Provider::OpenAI;
                let result = send(client_for(p)?, endpoint(p), &key, p, body, |_| {}).await?;
                let usage = USAGE.with(|v| v.take()).ok_or("缺少计费数据")?;
                Ok((result, usage))
            })
        },
        &mut out,
    )
    .await
    .unwrap();
    println!("平均费用 {mean} 纳美元");
}

#[tokio::test]
async fn paired_budget_and_accounting() {
    let valid = json!({"input_tokens":120,"input_tokens_details":{"cached_tokens":20},"output_tokens":30,"output_tokens_details":{"reasoning_tokens":15}});
    assert_eq!(cost(&valid).unwrap().0, 25200);
    for (budget, kind, count) in [
        (1, 0, 0),
        (MAX_CALL + 1, 0, 1),
        (100000000, 1, 1),
        (100000000, 2, 1),
        (100000000, 0, 2),
    ] {
        let mut calls = 0;
        let mut log = Vec::new();
        let result = run(
            budget,
            |body| {
                calls += 1;
                assert_eq!(body["model"], MODEL);
                let usage = if kind == 1 {
                    Value::Null
                } else {
                    valid.clone()
                };
                async move {
                    if kind == 2 {
                        return Err("模拟失败".into());
                    }
                    Ok((
                        Optimized {
                            optimized_text: "合成结果".into(),
                            questions: vec![],
                        },
                        usage,
                    ))
                }
            },
            &mut log,
        )
        .await;
        assert_eq!(calls, count);
        if count == 2 {
            assert_eq!(result.unwrap(), 25200);
            let rows: Vec<Value> = serde_json::Deserializer::from_slice(&log)
                .into_iter()
                .map(Result::unwrap)
                .collect();
            assert_eq!(rows.len(), 2);
            for (row, (id, mode)) in rows.iter().zip(PAIRS) {
                assert_eq!(row["id"], id);
                assert_eq!(row["mode"], mode);
            }
        } else {
            assert!(result.is_err());
        }
    }
}
