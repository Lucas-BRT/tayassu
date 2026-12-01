use super::*;

#[test]
fn account_id_normalizes_and_rejects_invalid_chars() {
    let valid: AccountId = "Agy_Student-1".parse().expect("valid account id");
    assert_eq!(valid.as_str(), "agy_student-1");

    let invalid = "bad/id".parse::<AccountId>();
    assert!(matches!(invalid, Err(CoreError::InvalidAccountId { .. })));
}

#[test]
fn provider_kind_parses_all_supported_agents_and_display_pads() {
    assert_eq!(
        "copilot".parse::<ProviderKind>().expect("copilot"),
        ProviderKind::Copilot
    );
    assert_eq!(
        "github-copilot".parse::<ProviderKind>().expect("alias"),
        ProviderKind::Copilot
    );
    assert_eq!(
        "opencode".parse::<ProviderKind>().expect("opencode"),
        ProviderKind::Opencode
    );

    let id: AccountId = "agy-pro".parse().expect("id");
    assert_eq!(format!("{id:<12}"), "agy-pro     ");
    assert_eq!(format!("{:<10}", ProviderKind::Agy), "agy       ");
}
