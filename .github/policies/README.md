# PR triage event policy

`Label PRs` and `Close Schema Version PRs` use `pull_request_target` to label
fork PRs and close outside PRs that change `SCHEMA_VERSION`. Both workflows
read PR data through the GitHub API and run without checking out contributor code.

GitHub stores the active policy in repository settings. To enable these two
workflows, a repository administrator runs this once from the repository root.

```sh
gh api --method POST repos/farion1231/cc-switch/actions/policies \
  --input .github/policies/pr-triage.json
```

On the next newly opened fork PR, check that `Label PRs` applies the matching
labels and `Close Schema Version PRs` runs for an outside author.
