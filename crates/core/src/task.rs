//! Ejecutor mínimo para futuros, sin dependencias externas.
//!
//! Solo para inicialización (p. ej. pedir adapter/device a wgpu). El trabajo largo del motor
//! va por el job system (`omega_jobs`), no por aquí.

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// Bloquea el hilo actual hasta que `future` se completa y devuelve su resultado.
pub fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => return output,
            // `park` puede despertar espuriamente; el bucle vuelve a hacer poll, que es correcto.
            Poll::Pending => thread::park(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::block_on;
    use std::sync::mpsc;
    use std::thread;

    #[test]
    fn ready_future_returns_value() {
        assert_eq!(block_on(async { 21 * 2 }), 42);
    }

    #[test]
    fn pending_future_is_woken_from_other_thread() {
        // Futuro que queda Pending hasta que otro hilo envía un valor y lo despierta.
        struct Recv {
            rx: mpsc::Receiver<u32>,
            waker_tx: Option<mpsc::Sender<std::task::Waker>>,
        }
        impl std::future::Future for Recv {
            type Output = u32;
            fn poll(
                mut self: std::pin::Pin<&mut Self>,
                cx: &mut std::task::Context<'_>,
            ) -> std::task::Poll<u32> {
                if let Ok(v) = self.rx.try_recv() {
                    return std::task::Poll::Ready(v);
                }
                if let Some(tx) = self.waker_tx.take() {
                    let _ = tx.send(cx.waker().clone());
                }
                std::task::Poll::Pending
            }
        }

        let (tx, rx) = mpsc::channel();
        let (waker_tx, waker_rx) = mpsc::channel::<std::task::Waker>();
        let handle = thread::spawn(move || {
            let waker = waker_rx.recv().expect("waker enviado por el futuro");
            tx.send(7).expect("receptor vivo");
            waker.wake();
        });
        let value = block_on(Recv {
            rx,
            waker_tx: Some(waker_tx),
        });
        handle.join().expect("hilo auxiliar sin pánico");
        assert_eq!(value, 7);
    }
}
