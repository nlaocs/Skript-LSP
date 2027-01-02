//! Inject complete, previously issued replies at the delivery boundary.
use super::*;
use std::cell::RefCell;
use std::sync::mpsc::{Receiver, Sender};

#[derive(Default)]
pub(in crate::host) struct Trace {
    pub issued: usize,
    pub received: usize,
    pub dropped: usize,
    pub refused: usize,
    pub duplicates: usize,
    pub replies: Vec<Saved>,
}

#[derive(Clone)]
pub(in crate::host) struct Saved(Response);

#[derive(Default)]
pub(in crate::host) struct Plan {
    pub old: Vec<Saved>,
    pub repeat_previous: bool,
    pub change_request: bool,
    pub wait: Option<Receiver<()>>,
    pub cancel_before: bool,
    pub cancel_after: bool,
    pub exchange: Option<(Sender<Saved>, Receiver<Saved>)>,
}

thread_local! {
    static TEST: RefCell<Option<(Plan, Trace)>> = const { RefCell::new(None) };
}

pub(in crate::host) fn trace<T>(plan: Plan, run: impl FnOnce() -> T) -> (T, Trace) {
    TEST.with(|t| assert!(t.replace(Some((plan, Trace::default()))).is_none()));
    let result = run();
    let (_, trace) = TEST.with(|t| t.take().unwrap());
    assert_eq!(trace.issued, trace.dropped);
    assert_eq!(trace.duplicates, trace.received);
    eprintln!(
        "issued={} refused={} resumed={} duplicate={} pending=0",
        trace.issued, trace.refused, trace.received, trace.duplicates
    );
    (result, trace)
}

pub(super) struct Scope;
impl Drop for Scope {
    fn drop(&mut self) {
        TEST.with_borrow_mut(|state| {
            if let Some((_, trace)) = state {
                trace.dropped += 1;
            }
        });
    }
}

pub(super) fn begin(batch: &Batch) -> Scope {
    TEST.with_borrow_mut(|state| {
        if let Some((plan, trace)) = state {
            trace.issued += 1;
            if plan.cancel_before {
                batch.cancellation.as_ref().unwrap().cancel();
            }
        }
    });
    Scope
}

pub(super) fn before_delivery(waiting: &mut Pending, reply: &Response) {
    TEST.with_borrow_mut(|state| {
        let Some((plan, trace)) = state else { return };
        let mut wrong = std::mem::take(&mut plan.old);
        if plan.repeat_previous {
            wrong.extend(trace.replies.last().cloned());
        }
        if let Some((send, recv)) = plan.exchange.take() {
            send.send(Saved(reply.clone())).unwrap();
            wrong.push(
                recv.recv_timeout(std::time::Duration::from_secs(90))
                    .unwrap(),
            );
        }
        if plan.change_request {
            let mut id = reply.clone();
            id.results[0].wire.request_id += 1;
            let mut parser = reply.clone();
            parser.results[0].wire.parser_id = "host.expression".into();
            wrong.extend([Saved(id), Saved(parser)]);
            let mut outside = reply.clone();
            outside.results[0].wire.nodes[0].span.virtual_range.end += 1;
            wrong.push(Saved(outside));
            let mut shifted = reply.issued.requests.clone();
            shifted[0].span.virtual_range.start += 1;
            wrong.push(Saved(Response {
                issued: Arc::new(Batch {
                    requests: shifted,
                    cancellation: None,
                }),
                results: reply.results.clone(),
            }));
        }
        if let Some(wait) = plan.wait.take() {
            wait.recv_timeout(std::time::Duration::from_secs(90))
                .unwrap();
        }
        for Saved(other) in wrong {
            assert!(matches!(
                waiting.receive(other),
                Err(HostError::InvalidParseResult { .. })
            ));
            assert!(Arc::ptr_eq(waiting.0.as_ref().unwrap(), &reply.issued));
            trace.refused += 1;
        }
        trace.replies.push(Saved(reply.clone()));
        if plan.cancel_after {
            reply.issued.cancellation.as_ref().unwrap().cancel();
        }
    });
}

pub(super) fn after_delivery(waiting: &mut Pending, duplicate: Response) {
    TEST.with_borrow_mut(|state| {
        if let Some((_, trace)) = state {
            trace.received += 1;
            assert!(waiting.0.is_none());
            assert!(waiting.receive(duplicate).is_err());
            trace.duplicates += 1;
        }
    });
}
