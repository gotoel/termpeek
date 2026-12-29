//! ssh-agent auth against the test container. Its own test binary (own
//! process) because it points SSH_AUTH_SOCK at a throwaway agent.

mod common;

use common::*;
use termpeek_core::*;

#[tokio::test(flavor = "multi_thread")]
async fn agent_auth_with_throwaway_agent() {
    let Some(env) = Env::get() else { return };
    // ecdsa on the old support container, ed25519 on the shared hosts.
    let Some(key) = env.file("id_ecdsa").or_else(|| env.file("id_ed25519")) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("agent.sock");
    // Start a private ssh-agent bound to a socket in our temp dir.
    let mut agent = match tokio::process::Command::new("ssh-agent")
        .arg("-D")
        .arg("-a")
        .arg(&sock)
        .stdout(std::process::Stdio::null())
        .spawn()
    {
        Ok(a) => a,
        Err(_) => {
            eprintln!("skipping: ssh-agent not available");
            return;
        }
    };
    for _ in 0..50 {
        if sock.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let added = tokio::process::Command::new("ssh-add")
        .arg("-q")
        .arg(&key)
        .env("SSH_AUTH_SOCK", &sock)
        .status()
        .await
        .unwrap();
    assert!(added.success());
    // Only this test runs in this process, so mutating the env is safe here.
    std::env::set_var("SSH_AUTH_SOCK", &sock);

    let p = TestPrompter::new().arc();
    let c = Connection::connect(
        env.params(AuthConfig::Agent),
        trusted_known_hosts(&env, dir.path()),
        p.clone(),
        no_creds(),
    )
    .await
    .expect("agent auth");
    {
        let calls = p.calls.lock().unwrap();
        assert_eq!(
            calls.password + calls.passphrase + calls.interactive.len(),
            0
        );
    }
    c.disconnect().await.unwrap();

    // Key session whose key is in the agent uses the agent (no key read
    // needed beyond the public half). Point at the encrypted key, which is
    // NOT in the agent: the agent step is skipped and we get a passphrase prompt.
    if let (Some(enc), Some(pass)) = (env.file("id_ed25519_enc"), env.read("passphrase")) {
        let p = TestPrompter::new().passphrase(&pass).arc();
        let c = Connection::connect(
            env.params(AuthConfig::Key {
                key_path: enc,
                cert_path: None,
                credential_id: None,
            }),
            trusted_known_hosts(&env, dir.path()),
            p.clone(),
            no_creds(),
        )
        .await
        .expect("key auth alongside agent");
        assert_eq!(p.calls.lock().unwrap().passphrase, 1);
        c.disconnect().await.unwrap();
    }
    let _ = agent.kill().await;
}
