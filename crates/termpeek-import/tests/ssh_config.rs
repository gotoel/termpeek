//! OpenSSH config importer tests.

use termpeek_import::{ssh_config, Limits, SessionKind};

const CFG: &[u8] = include_bytes!("fixtures/ssh_config");

fn parse() -> termpeek_import::ImportPreview {
    ssh_config::parse_bytes(CFG, &Limits::default()).expect("parse")
}

#[test]
fn basic_host_block() {
    let p = parse();
    let s = p.sessions.iter().find(|s| s.name == "app-prod-01").unwrap();
    assert_eq!(s.host, "10.0.0.11");
    assert_eq!(s.port, 2200);
    assert_eq!(s.user, "deploy");
    assert_eq!(s.private_key_path.as_deref(), Some("~/.ssh/id_ed25519"));
    assert_eq!(
        s.certificate_path.as_deref(),
        Some("~/.ssh/id_ed25519-cert.pub")
    );
    assert!(s.x11);
    assert!(s.agent_forward);
    assert_eq!(s.kind, SessionKind::Ssh);
}

#[test]
fn proxy_jump_full_chain_and_forward_warning() {
    let p = parse();
    let s = p.sessions.iter().find(|s| s.name == "db").unwrap();
    let gw = s.gateway.as_ref().unwrap();
    assert_eq!(gw.host, "bastion-01");
    assert_eq!(gw.user, "jump");
    assert_eq!(gw.port, 22);
    assert_eq!(s.gateway_chain.len(), 2);
    assert_eq!(s.gateway_chain[0], *gw);
    assert_eq!(s.gateway_chain[1].host, "gw2");
    assert_eq!(s.gateway_chain[1].user, "");
    assert_eq!(s.gateway_chain[1].port, 22);
    assert!(!s.warnings.iter().any(|w| w.contains("multiple hops")));
    assert!(s
        .warnings
        .iter()
        .any(|w| w.contains("LocalForward not imported")));
}

fn one(cfg: &str) -> termpeek_import::ImportedSession {
    let mut p = ssh_config::parse_bytes(cfg.as_bytes(), &Limits::default()).expect("parse");
    p.sessions.remove(0)
}

#[test]
fn proxy_jump_three_hops_in_order_with_ports_users_and_ipv6() {
    let s = one(
        "Host t\n  HostName target\n  ProxyJump a@h1:2201, h2 ,b@[fd00::2]:2203,[::1],fe80::5\n",
    );
    let hops: Vec<(&str, u16, &str)> = s
        .gateway_chain
        .iter()
        .map(|g| (g.host.as_str(), g.port, g.user.as_str()))
        .collect();
    assert_eq!(
        hops,
        vec![
            ("h1", 2201, "a"),
            ("h2", 22, ""),
            ("fd00::2", 2203, "b"),
            ("::1", 22, ""),
            ("fe80::5", 22, ""),
        ]
    );
    assert_eq!(s.gateway.as_ref(), s.gateway_chain.first());
}

#[test]
fn proxy_jump_single_hop_and_none() {
    let s = one("Host t\n  ProxyJump bastion\n");
    assert_eq!(s.gateway_chain.len(), 1);
    assert_eq!(s.gateway.as_ref().unwrap().host, "bastion");
    let s = one("Host t\n  ProxyJump none\n");
    assert!(s.gateway.is_none());
    assert!(s.gateway_chain.is_empty());
    let s = one("Host t\n  HostName x\n");
    assert!(s.gateway_chain.is_empty());
}

#[test]
fn proxy_jump_too_many_or_empty_hops_not_imported() {
    let chain = (0..=ssh_config::MAX_PROXY_JUMP_HOPS)
        .map(|i| format!("h{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let s = one(&format!("Host t\n  ProxyJump {chain}\n"));
    assert!(s.gateway.is_none() && s.gateway_chain.is_empty());
    assert!(s.warnings.iter().any(|w| w.contains("more than")));
    let s = one("Host t\n  ProxyJump user@,h2\n");
    assert!(s.gateway.is_none() && s.gateway_chain.is_empty());
    assert!(s.warnings.iter().any(|w| w.contains("empty host")));
    // Exactly the maximum is fine.
    let chain = (0..ssh_config::MAX_PROXY_JUMP_HOPS)
        .map(|i| format!("h{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let s = one(&format!("Host t\n  ProxyJump {chain}\n"));
    assert_eq!(s.gateway_chain.len(), ssh_config::MAX_PROXY_JUMP_HOPS);
}

#[test]
fn wildcard_skipped() {
    let p = parse();
    assert!(p.sessions.iter().all(|s| s.name != "*.internal"));
    assert!(p.warnings.iter().any(|w| w.contains("wildcard")));
}

#[test]
fn equals_syntax_host() {
    let p = parse();
    assert!(p
        .sessions
        .iter()
        .any(|s| s.name == "weird=name" || s.host == "weird-host"));
}

#[test]
fn match_exec_not_evaluated() {
    let p = parse();
    assert!(p
        .warnings
        .iter()
        .any(|w| w.contains("Match exec") && w.contains("not executed")));
    // The option inside the Match block must not leak into any session.
    assert!(p.sessions.iter().all(|s| s.user != "shouldbeignored"));
}

#[test]
fn include_not_followed() {
    let p = parse();
    assert!(p.warnings.iter().any(|w| w.contains("Include")));
}
