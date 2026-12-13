use std::sync::Mutex;
use tokio::sync::watch;

/// 仅向发起窗口的本轮通道传正文，序号从零开始，不携带模型原始事件。
#[derive(serde::Serialize)]
pub(crate) struct Delta {
    seq: u32,
    text: String,
}

/// 每个请求独占发送端。关闭或取消后丢弃片段，绝不影响最终结果的独立校验。
pub(crate) fn sender(
    gate: &GenerationGate,
    ticket: u64,
    channel: tauri::ipc::Channel<Delta>,
) -> impl FnMut(&str) + '_ {
    let mut seq = 0;
    let mut connected = true;
    move |text| {
        if !connected || !gate.is_current(ticket).unwrap_or(false) {
            return;
        }
        connected = channel
            .send(Delta {
                seq,
                text: text.into(),
            })
            .is_ok();
        seq += 1;
    }
}

/// 串行化请求版本与副作用提交；取消或新请求会使旧版本失效。
pub struct GenerationGate {
    revision: Mutex<u64>,
    changed: watch::Sender<()>,
}

impl Default for GenerationGate {
    fn default() -> Self {
        Self {
            revision: Mutex::new(0),
            changed: watch::channel(()).0,
        }
    }
}

impl GenerationGate {
    /// 启动新版本，并使以前的请求失效。
    pub fn advance(&self) -> Result<u64, String> {
        let mut value = self.revision.lock().map_err(|_| "请求状态不可用")?;
        *value = value.wrapping_add(1);
        // 票据递增和唤醒在同一临界区，后续请求不会收到上一次取消的通知。
        self.changed.send_replace(());
        Ok(*value)
    }

    /// 仅在票据有效时轮询请求。取消会丢弃本地 future，已发送的内容无法收回。
    pub async fn run<T>(
        &self,
        ticket: u64,
        request: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        // 先订阅再复核，覆盖取消发生在发起请求之前和等待期间这两种时序。
        let mut changes = self.changed.subscribe();
        let canceled = "请求已取消或被新请求取代";
        if !self.is_current(ticket)? {
            return Err(canceled.into());
        }
        tokio::select! {
            biased;
            _ = changes.changed() => Err(canceled.into()),
            response = request => response,
        }
    }

    /// 当前版本匹配时提交副作用；锁确保取消和提交按顺序生效。
    pub fn if_current<T>(
        &self,
        ticket: u64,
        action: impl FnOnce() -> Result<T, String>,
    ) -> Result<Option<T>, String> {
        let value = self.revision.lock().map_err(|_| "请求状态不可用")?;
        if *value != ticket {
            return Ok(None);
        }
        action().map(Some)
    }

    /// 只检查版本，不更改状态。
    pub fn is_current(&self, ticket: u64) -> Result<bool, String> {
        Ok(*self.revision.lock().map_err(|_| "请求状态不可用")? == ticket)
    }

    /// 仅在派发剪贴板请求期间锁住票据，外部进程的执行与等待不持锁。
    pub fn dispatch_guard(&self, ticket: u64) -> Result<std::sync::MutexGuard<'_, u64>, String> {
        let guard = self.revision.lock().map_err(|_| "请求状态不可用")?;
        if *guard != ticket {
            return Err("请求已取消或被新请求取代".into());
        }
        Ok(guard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    };

    #[test]
    fn progress_is_local_to_its_ticket_even_when_another_window_cancels() {
        use tauri::ipc::{Channel, InvokeResponseBody};
        let (tx, rx) = mpsc::channel();
        let channel = Channel::new(move |body| {
            if let InvokeResponseBody::Json(value) = body {
                tx.send(serde_json::from_str::<serde_json::Value>(&value).unwrap())
                    .unwrap();
            }
            Ok(())
        });
        let main = GenerationGate::default();
        let popup = GenerationGate::default();
        let mut emit = sender(&main, main.advance().unwrap(), channel);
        emit("甲");
        popup.advance().unwrap();
        emit("乙");
        main.advance().unwrap();
        emit("迟到");
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            [
                serde_json::json!({"seq":0,"text":"甲"}),
                serde_json::json!({"seq":1,"text":"乙"})
            ]
        );
        let broken = Channel::new(|_| Err(std::io::Error::other("通道关闭").into()));
        let mut closed = sender(&main, main.advance().unwrap(), broken);
        closed("中断");
        closed("停止");
    }

    #[tokio::test]
    async fn advancing_drops_an_inflight_request_and_allows_the_next_one() {
        let gate = Arc::new(GenerationGate::default());
        let ticket = gate.advance().unwrap();
        let (started, ready) = tokio::sync::oneshot::channel();
        let (reply, pending) = tokio::sync::oneshot::channel::<()>();
        let worker = gate.clone();
        let waiting = tokio::spawn(async move {
            worker
                .run(ticket, async {
                    started.send(()).unwrap();
                    pending.await.map_err(|_| "连接中断".into())
                })
                .await
        });
        ready.await.unwrap();
        let next = gate.advance().unwrap();
        let error = tokio::time::timeout(std::time::Duration::from_secs(2), waiting)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert!(error.contains("已取消"));
        assert!(reply.is_closed());
        assert_eq!(gate.run(next, async { Ok(42) }).await, Ok(42));
        // 已经失效的任务连第一次轮询都不应进入。
        assert!(
            gate.run::<()>(ticket, async { panic!("旧任务不应发送") })
                .await
                .is_err()
        );
    }

    #[test]
    fn cancellation_and_new_request_block_late_side_effects() {
        let gate = Arc::new(GenerationGate::default());
        let writes = Arc::new(AtomicUsize::new(0));
        let ticket = gate.advance().unwrap();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (continue_tx, continue_rx) = mpsc::channel();
        let worker_gate = gate.clone();
        let worker_writes = writes.clone();
        let worker = std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            continue_rx.recv().unwrap();
            worker_gate
                .if_current(ticket, || {
                    worker_writes.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })
                .unwrap()
        });
        ready_rx.recv().unwrap();
        gate.advance().unwrap();
        continue_tx.send(()).unwrap();
        assert!(worker.join().unwrap().is_none());
        assert_eq!(writes.load(Ordering::SeqCst), 0);
        let current = gate.advance().unwrap();
        assert_eq!(gate.if_current(current, || Ok(42)).unwrap(), Some(42));
        assert!(!gate.is_current(ticket).unwrap());
    }
}
