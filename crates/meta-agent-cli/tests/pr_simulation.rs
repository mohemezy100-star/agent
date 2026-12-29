use std::process::Command;

#[test]
fn simulated_pr_pass_fail_and_error_exit_codes() {
    let binary=env!("CARGO_BIN_EXE_meta-agent");
    let root=std::env::temp_dir().join(format!("meta-agent-pr-sim-{}",std::process::id()));
    assert!(std::fs::create_dir_all(&root).is_ok());
    let pass=root.join("pass.patch");
    let fail=root.join("fail.patch");
    assert!(std::fs::write(&pass,"diff --git a/src/a.rs b/src/a.rs\n+++ b/src/a.rs\n@@ -0,0 +1,1 @@\n+fn safe() {}\n").is_ok());
    assert!(std::fs::write(&fail,"diff --git a/src/a.rs b/src/a.rs\n+++ b/src/a.rs\n@@ -0,0 +1,1 @@\n+std::mem::uninitialized();\n").is_ok());
    let workspace=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let pass_status=Command::new(binary).args(["ci-gate","--patch-file"]).arg(&pass).current_dir(&workspace).status();
    assert!(pass_status.is_ok_and(|s|s.code()==Some(0)));
    let fail_status=Command::new(binary).args(["ci-gate","--patch-file"]).arg(&fail).current_dir(&workspace).status();
    assert!(fail_status.is_ok_and(|s|s.code()==Some(1)));
    let error_status=Command::new(binary).args(["ci-gate","--patch-file"]).arg(root.join("missing.patch")).current_dir(&workspace).status();
    assert!(error_status.is_ok_and(|s|s.code()==Some(2)));
    let _=std::fs::remove_dir_all(root);
}
