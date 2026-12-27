use super::*;

#[test]
fn exact_host_precedes_substring_matches_on_enter() {
    let hosts = aliases("Host a-dev dev staging");
    assert_eq!(matches(&hosts, " DEV ")[0].name(), "dev");
    assert_eq!(matches(&hosts, "other.example")[0].name(), "other.example");
    assert!(matches(&hosts, "other;id").is_empty());
}

#[test]
fn discovers_only_concrete_aliases_and_keeps_first_spelling() {
    let hosts = aliases(
        "# Host hidden\n Host = Prod dev # ignored\nHostName internal\nhOSt=prod\nHost\t\"db-1\" *.example !excluded test?\nMatch host private",
    );
    assert_eq!(
        hosts.iter().map(Host::name).collect::<Vec<_>>(),
        ["db-1", "dev", "Prod"]
    );
}

#[test]
fn rejects_options_shell_syntax_and_multiple_arguments() {
    assert!(Host::parse("-oProxyCommand=x").is_none());
    assert!(Host::parse("-V").is_none());
    assert!(Host::parse("dev;id").is_none());
    assert!(Host::parse("$(id)").is_none());
    assert!(Host::parse("dev\nother").is_none());
    assert!(Host::parse("").is_none());
}

#[test]
fn leaves_alias_resolution_to_each_client() {
    let host = Host::parse("dev_1.example.org").unwrap();
    assert_eq!(host.command(Protocol::Ssh), "ssh dev_1.example.org");
    assert_eq!(host.command(Protocol::Sftp), "sftp dev_1.example.org");
}
