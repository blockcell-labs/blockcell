use super::*;

#[test]
fn only_enqueue_attempts_start_cooldown_and_only_success_notifies() {
    let mut requests = HashMap::new();
    for state in [
        Ok(true),
        Err(blockcell_core::Error::Other("unavailable".into())),
    ] {
        assert!(!request_capability(
            &mut requests,
            "skill",
            "cap",
            10,
            || state,
            || unreachable!()
        ));
        assert!(requests.is_empty());
    }
    assert!(!request_capability(
        &mut requests,
        "skill",
        "cap",
        10,
        || Ok(false),
        || { Err(blockcell_core::Error::Other("busy".into())) }
    ));
    assert_eq!(requests["cap"], 10);
    assert!(!request_capability(
        &mut requests,
        "other",
        "cap",
        86409,
        || unreachable!(),
        || unreachable!()
    ));
    assert!(request_capability(
        &mut requests,
        "other",
        "cap",
        86410,
        || Ok(false),
        || Ok("workflow".into())
    ));
    assert_eq!(requests["cap"], 86410);
}
