use std::sync::Mutex;

/// 串行化请求版本与副作用提交；取消或新请求会使旧版本失效。
#[derive(Default)]
pub struct GenerationGate(Mutex<u64>);

impl GenerationGate {
    /// 启动新版本，并使以前的请求失效。
    pub fn advance(&self) -> Result<u64, String> {
        let mut value = self.0.lock().map_err(|_| "请求状态不可用")?;
        *value = value.wrapping_add(1);
        Ok(*value)
    }

    /// 当前版本匹配时提交副作用；锁确保取消和提交按顺序生效。
    pub fn if_current<T>(
        &self,
        ticket: u64,
        action: impl FnOnce() -> Result<T, String>,
    ) -> Result<Option<T>, String> {
        let value = self.0.lock().map_err(|_| "请求状态不可用")?;
        if *value != ticket {
            return Ok(None);
        }
        action().map(Some)
    }

    /// 只检查版本，不更改状态。
    pub fn is_current(&self, ticket: u64) -> Result<bool, String> {
        Ok(*self.0.lock().map_err(|_| "请求状态不可用")? == ticket)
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
