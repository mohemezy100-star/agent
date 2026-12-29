# Branch protection

Configure a ruleset for `main` in GitHub repository settings:

- Require pull requests before merging.
- Require at least one approval, subject to repository review policy.
- Require status checks to pass; select the exact check `meta-agent-gate`.
- Require branches to be up to date.
- Require conversation resolution.
- Block force pushes and branch deletion.
- Avoid administrator bypass unless explicitly approved.

The workflow job name is `meta-agent-gate`; individual steps are not separate status checks. Inspect the PR Checks tab before requiring checks from other workflows. These settings are documented, not changed by this commit.
