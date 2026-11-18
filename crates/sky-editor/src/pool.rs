//! Worker pool. Requests are routed round-robin (or to a fixed worker) and
//! resolve as futures; progress messages are forwarded to an optional callback.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use futures::channel::oneshot;
use js_sys::{Array, Object, Reflect, Uint8Array};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{MessageEvent, Worker, WorkerOptions, WorkerType};

use crate::protocol::*;

type ProgressFn = Box<dyn Fn(Stage, u32, u32)>;

struct Pending {
    tx: Option<oneshot::Sender<ResponseBody>>,
    progress: Option<ProgressFn>,
}

pub struct Pool {
    workers: Vec<Worker>,
    next_worker: Cell<usize>,
    next_id: Cell<u32>,
    pending: Rc<RefCell<HashMap<u32, Pending>>>,
    in_flight: Rc<Cell<u32>>,
}

impl Pool {
    pub fn new(count: usize) -> Result<Rc<Pool>, String> {
        let pending: Rc<RefCell<HashMap<u32, Pending>>> = Rc::new(RefCell::new(HashMap::new()));
        let in_flight: Rc<Cell<u32>> = Rc::new(Cell::new(0));
        let mut workers = Vec::new();
        for i in 0..count.max(1) {
            let opts = WorkerOptions::new();
            opts.set_type(WorkerType::Module);
            opts.set_name(&format!("sky-worker-{i}"));
            let w = Worker::new_with_options("./worker.js", &opts).map_err(|e| format!("cannot start worker: {e:?}"))?;
            let pend = pending.clone();
            let inf = in_flight.clone();
            let on_msg = Closure::<dyn FnMut(MessageEvent)>::new(move |ev: MessageEvent| {
                let arr: Uint8Array = ev.data().unchecked_into();
                let resp: Response = match postcard::from_bytes(&arr.to_vec()) {
                    Ok(r) => r,
                    Err(e) => {
                        web_sys::console::error_1(&format!("bad worker response: {e}").into());
                        return;
                    }
                };
                let mut map = pend.borrow_mut();
                if let ResponseBody::Progress { stage, done, total } = &resp.body {
                    if let Some(Pending { progress: Some(p), .. }) = map.get(&resp.id) {
                        p(*stage, *done, *total);
                    }
                    return;
                }
                if let Some(mut p) = map.remove(&resp.id) {
                    inf.set(inf.get().saturating_sub(1u32));
                    if let Some(tx) = p.tx.take() {
                        let _ = tx.send(resp.body);
                    }
                }
            });
            w.set_onmessage(Some(on_msg.as_ref().unchecked_ref()));
            on_msg.forget();
            let on_err = Closure::<dyn FnMut(web_sys::ErrorEvent)>::new(|e: web_sys::ErrorEvent| {
                web_sys::console::error_1(&format!("worker error: {}", e.message()).into());
            });
            w.set_onerror(Some(on_err.as_ref().unchecked_ref()));
            on_err.forget();
            workers.push(w);
        }
        Ok(Rc::new(Pool { workers, next_worker: Cell::new(0), next_id: Cell::new(1), pending, in_flight }))
    }

    pub fn len(&self) -> usize {
        self.workers.len()
    }

    pub fn in_flight(&self) -> u32 {
        self.in_flight.get()
    }

    fn post(&self, worker: usize, body: RequestBody, source: Option<&JsValue>, progress: Option<ProgressFn>) -> oneshot::Receiver<ResponseBody> {
        let id = self.next_id.get();
        self.next_id.set(id.wrapping_add(1));
        let (tx, rx) = oneshot::channel();
        self.pending.borrow_mut().insert(id, Pending { tx: Some(tx), progress });
        self.in_flight.set(self.in_flight.get() + 1);
        let bytes = postcard::to_allocvec(&Request { id, body }).expect("encode request");
        let bin = Uint8Array::from(bytes.as_slice());
        let env = Object::new();
        let _ = Reflect::set(&env, &"bin".into(), &bin);
        if let Some(s) = source {
            let _ = Reflect::set(&env, &"source".into(), s);
        }
        let transfer = Array::of1(&bin.buffer());
        if let Err(e) = self.workers[worker].post_message_with_transfer(&env, &transfer) {
            // The worker never got the request, so it can never answer: settle the
            // future now instead of leaving it (and one `buffer_unordered` slot)
            // pending forever.
            web_sys::console::error_1(&e);
            self.in_flight.set(self.in_flight.get().saturating_sub(1));
            if let Some(mut p) = self.pending.borrow_mut().remove(&id) {
                if let Some(tx) = p.tx.take() {
                    let _ = tx.send(ResponseBody::Failed(sky_core::Error::io(format!(
                        "cannot post to worker {worker}: {}",
                        js_sys::Error::from(e).message()
                    ))));
                }
            }
        }
        rx
    }

    /// Send to one specific worker.
    pub async fn request_on(&self, worker: usize, body: RequestBody, source: Option<&JsValue>, progress: Option<ProgressFn>) -> ResponseBody {
        let rx = self.post(worker % self.workers.len(), body, source, progress);
        rx.await.unwrap_or(ResponseBody::Failed(sky_core::Error::io("worker dropped the request")))
    }

    /// Send to the next worker round-robin.
    pub async fn request(&self, body: RequestBody) -> ResponseBody {
        let w = self.next_worker.get();
        self.next_worker.set((w + 1) % self.workers.len());
        self.request_on(w, body, None, None).await
    }

    /// Send to the next worker, retrying a `Failed` reply a few times. A dev
    /// server (or a directory handle) can drop a single fetch under load; without
    /// this, one dropped request would permanently exclude that mesh from the
    /// level (`mesh_failures` is never retried downstream).
    pub async fn request_retry<F>(&self, make: F, attempts: u32) -> ResponseBody
    where
        F: Fn() -> RequestBody,
    {
        let attempts = attempts.max(1);
        let mut attempt = 0;
        loop {
            attempt += 1;
            match self.request(make()).await {
                ResponseBody::Failed(e) if attempt < attempts => {
                    web_sys::console::warn_1(&format!("request failed, retrying ({attempt}/{}): {}", attempts - 1, e.message).into());
                }
                other => return other,
            }
        }
    }

    /// Give every worker the same directory source.
    pub async fn set_source(&self, source: &JsValue) -> Result<(), sky_core::Error> {
        let futs: Vec<_> = (0..self.workers.len()).map(|w| self.post(w, RequestBody::SetSource, Some(source), None)).collect();
        for rx in futs {
            match rx.await {
                Ok(ResponseBody::Ready) => {}
                Ok(ResponseBody::Failed(e)) => return Err(e),
                _ => return Err(sky_core::Error::io("worker did not acknowledge the directory")),
            }
        }
        Ok(())
    }
}
