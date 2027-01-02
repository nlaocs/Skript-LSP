//! A query is issued by one candidate in one host call. Even identical
//! requests in repeated calls have different owners. Never reconstruct the
//! owner from guest fields or stamp a response with the current waiter.
use super::*;

struct Batch {
    requests: Vec<ParseRequest>,
    cancellation: Option<DocumentCancellationToken>,
}

struct Pending(Option<Arc<Batch>>);

#[cfg_attr(test, derive(Clone))]
struct Response {
    issued: Arc<Batch>,
    results: Vec<ExecutedParseResult>,
}

impl Pending {
    fn receive(&mut self, reply: Response) -> Result<Vec<ExecutedParseResult>, HostError> {
        let invalid = || HostError::InvalidParseResult {
            parser_id: "child query".into(),
            message: "response does not belong to this pending invocation".into(),
        };
        let expected = self.0.as_ref().ok_or_else(invalid)?;
        if expected
            .cancellation
            .as_ref()
            .is_some_and(DocumentCancellationToken::is_cancelled)
        {
            self.0 = None;
            return Err(skript_parser::ParseCancelled.into());
        }
        if !Arc::ptr_eq(expected, &reply.issued) || expected.requests.len() != reply.results.len() {
            return Err(invalid());
        }
        // execute_parse_requests checked the complete wire shape against the
        // issued spans before minting tokens. Check the order at delivery.
        for (request, result) in expected.requests.iter().zip(&reply.results) {
            if request.request_id != result.wire.request_id
                || request.parser_id != result.wire.parser_id
                || result.wire.host_token == 0
                || result.wire.nodes.iter().any(|node| {
                    node.span.virtual_range.start < request.span.virtual_range.start
                        || node.span.virtual_range.end > request.span.virtual_range.end
                })
            {
                return Err(invalid());
            }
        }
        self.0 = None;
        Ok(reply.results)
    }
}

pub(super) fn query(
    host: &mut ParserHost,
    transaction: &ParseTransaction,
    component: usize,
    context: &InvocationContext,
    parent_context: Option<&WitParseContext>,
    requests: Vec<ParseRequest>,
) -> Result<Vec<ExecutedParseResult>, HostError> {
    let issued = Arc::new(Batch {
        requests,
        cancellation: host.native_cancellation.clone(),
    });
    let mut waiting = Pending(Some(issued.clone()));
    #[cfg(test)]
    let _scope = tests::begin(&issued);
    let results = host.execute_parse_requests(
        transaction,
        Some(component),
        context,
        parent_context,
        issued.requests.clone(),
    )?;
    let reply = Response { issued, results };
    #[cfg(feature = "test-child-responses")]
    boundary::notify(&host.components[component].manifest.component_id);
    #[cfg(test)]
    tests::before_delivery(&mut waiting, &reply);
    #[cfg(test)]
    let duplicate = reply.clone();
    let accepted = waiting.receive(reply);
    #[cfg(test)]
    if matches!(accepted, Err(HostError::Cancelled(_))) {
        assert!(waiting.0.is_none());
        assert!(waiting.receive(duplicate.clone()).is_err());
    }
    let accepted = accepted?;
    #[cfg(test)]
    tests::after_delivery(&mut waiting, duplicate);
    Ok(accepted)
}

#[cfg(test)]
pub(super) mod tests;

#[cfg(feature = "test-child-responses")]
pub(super) mod boundary {
    use std::cell::RefCell;

    thread_local! {
        static PAUSE: RefCell<Option<Box<dyn FnOnce(&str)>>> = RefCell::new(None);
    }

    /// Attach the owner's generation to a standalone expression trial.
    pub fn observe_generation(
        host: &mut super::ParserHost,
        token: super::DocumentCancellationToken,
    ) {
        host.native_cancellation = Some(token);
    }

    /// One-shot synchronization for cross-crate integration tests.
    pub fn before_child_response(callback: impl FnOnce(&str) + 'static) {
        PAUSE.with(|pause| assert!(pause.replace(Some(Box::new(callback))).is_none()));
    }

    pub(super) fn notify(component: &str) {
        let callback = PAUSE.with(|pause| pause.take());
        if let Some(callback) = callback {
            callback(component);
        }
    }
}
