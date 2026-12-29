# Branch protection

Configure a ruleset for `main` in GitHub repository settings:

- Require pull requests before merging.
- Require at least one approval, subject to repository review policy.
- Require status checks to pass; select the exact job check `meta-agent-gate`.
- Require branches to be up to date.
- Require conversation resolution.
- Block force pushes and branch deletion.
- Avoid administrator bypass unless explicitly approved.

`meta-agent-gate` is the required check produced by the Meta-Agent Gate workflow. `quality` is a duplicate Rust quality workflow and is not required by this ruleset. Do not require workflow step names as checks.

Both previous failed jobs had no runner assigned (`runner_id: 0`, empty runner name, zero steps). Their workflow syntax, PR triggers, read-only permissions, concurrency configuration, and checkout SHA were valid. The workflows now target the explicit GitHub-hosted `ubuntu-24.04` label; this is a runner-allocation mitigation, not proof that the hosting issue is resolved.

These settings are documented, not changed by this commit.
