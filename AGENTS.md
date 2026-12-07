# fatfish

- Merge gate: `sh scripts/check.sh` exiting `0` on the PR head. Never enable auto-merge.
- PRs: one branch per change against `main`; update by merging `main`; never force-push or rebase a pushed branch.
- Synthetic data only: never touch the host user's `~/.config/fatfish`, `~/.local/share/fatfish`, or Keychain, and never run `init`, `forget`, or toggle sources on a real machine.
