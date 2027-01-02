//! Exercise cancellation through the registered parser, including a failed restart.
use super::*;

const INPUT: &str = "probe tok7";
const WORD: usize = 1;

fn cancelled(restart_safe: bool) -> ParserHost {
    let mut host = if restart_safe {
        fixture_with_provider("word-restart.wasm")
    } else {
        fixture()
    };
    assert_eq!(host.components[WORD].manifest.component_id, "example.word");
    assert_eq!(
        host.components[WORD].store.data().interrupt_safe,
        restart_safe
    );
    let token = DocumentCancellationToken::new();
    host.native_cancellation = Some(token.clone());
    host.components[WORD]
        .store
        .data_mut()
        .cancel_token_after_state_put = Some(("visited".into(), token.clone()));
    // Allow the looping opt-in guest to reach an epoch check before it runs out
    // of fuel. The ordinary guest always uses its normal budgets and returns.
    let budget = host.config.fuel_per_call;
    if restart_safe {
        host.config.fuel_per_call = 1_000_000_000;
    }
    let first = run(&mut host, 1, "Required", INPUT, false);
    host.config.fuel_per_call = budget;
    assert!(token.is_cancelled(), "state-store.put must have succeeded");
    let error = first.result.as_ref().unwrap_err();
    assert!(
        skript_parser::parse_cancellation(error).is_some(),
        "{error:?}"
    );
    assert_eq!(first.words, 1);
    assert!(!first.visited);
    assert_eq!(first.entries("Required"), 0);
    let entry = &host.components[WORD];
    let data = entry.store.data();
    println!(
        "restart-safe={restart_safe} epoch={} pending={} disabled={} calls={}",
        data.epoch_cancelled, entry.restart_pending, entry.disabled, data.guest_hook_calls
    );
    assert_eq!(data.epoch_cancelled, restart_safe);
    assert_eq!(data.guest_hook_calls, 1);
    assert!(data.invocation.is_none() && data.dynamic_syntax_update.is_none());
    assert!(!entry.disabled);
    assert!(host.active_parse_requests.is_empty());
    host.native_cancellation = Some(DocumentCancellationToken::new());
    host
}

#[test]
#[ignore = "requires both word components and the probe guest"]
fn parser_cancellation_only_restarts_opted_in_guests() {
    let baseline = run(&mut fixture(), 2, "Required", INPUT, false);
    baseline.accepted("Required");
    assert!(baseline.words > 0 && baseline.visited);
    for safe in [false, true] {
        let mut host = cancelled(safe);
        host.ensure_component_ready(WORD).unwrap();
        let entry = &host.components[WORD];
        assert!(!entry.disabled && !entry.restart_pending);
        let data = entry.store.data();
        assert!(!data.epoch_cancelled && !data.initializing);
        // The probe and invocation counter are attached to the old Store.
        assert_eq!(data.catalog_measurement.is_none(), safe);
        assert_eq!(data.guest_hook_calls, u64::from(!safe));
        println!(
            "restart-safe={safe} replaced={} hooks before next request={}",
            data.catalog_measurement.is_none(),
            data.guest_hook_calls
        );
        let retry = run(&mut host, 2, "Required", INPUT, false);
        let result = retry.accepted("Required");
        assert_eq!(result.metadata, baseline.accepted("Required").metadata);
        assert_eq!(retry.words, baseline.words);
        assert_eq!(retry.parents, baseline.parents);
        assert_eq!(retry.parsed().calls, baseline.parsed().calls);
        assert!(retry.visited);
    }
}

#[test]
#[ignore = "requires both word components and the probe guest"]
fn failed_parser_restart_leaves_independent_handlers_usable() {
    let baseline = run(&mut fixture(), 3, "Fallback", INPUT, false);
    let expected = baseline.fallback();
    for tamper_handlers in [false, true] {
        let mut host = cancelled(true);
        let token = DocumentCancellationToken::new();
        host.native_cancellation = Some(token.clone());
        host.components[WORD].cancel_during_restart_initialize = Some(token);
        let cancelled = host.ensure_component_ready(WORD).unwrap_err();
        assert!(matches!(cancelled, HostError::Cancelled(_)));
        assert!(host.components[WORD].restart_pending);
        assert!(!host.components[WORD].disabled);
        host.native_cancellation = Some(DocumentCancellationToken::new());
        let entry = &mut host.components[WORD];
        if tamper_handlers {
            entry
                .registered_handler_bindings
                .push(WitRegisteredHandlerBinding {
                    handler_id: "unmatched".into(),
                    definition_ids: vec![],
                    registration_ids: vec![],
                });
        } else {
            entry.manifest.component_version.push_str("-changed");
        }
        let error = host.ensure_component_ready(WORD).unwrap_err();
        println!(
            "tamper-handlers={tamper_handlers} restart fault={error:?} disabled={}",
            host.components[WORD].disabled
        );
        assert!(matches!(
            error,
            HostError::Runtime {
                operation: "restart after cancellation",
                ..
            }
        ));
        let entry = &host.components[WORD];
        assert!(entry.disabled && entry.restart_pending);
        assert_eq!(entry.store.data().guest_hook_calls, 0);
        assert!(entry.store.data().invocation.is_none());
        assert!(host.ensure_component_ready(WORD).is_err());
        let blocked = run(&mut host, 2, "Required", INPUT, false);
        assert_eq!(blocked.words, 0);
        assert!(!blocked.visited);
        assert!(
            !blocked
                .result
                .as_ref()
                .is_ok_and(|r| r.matches.selected.is_some() || !r.calls.is_empty())
        );
        let independent = run(&mut host, 3, "Fallback", INPUT, false);
        assert_eq!(independent.words, 0);
        assert_eq!(independent.fallback(), expected);
        assert_eq!(independent.parents, baseline.parents);
        assert_eq!(independent.parsed().calls, baseline.parsed().calls);
        assert!(host.components[WORD].disabled);
        assert_eq!(host.components[WORD].store.data().guest_hook_calls, 0);
    }
}
