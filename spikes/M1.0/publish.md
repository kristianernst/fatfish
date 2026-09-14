# Publish after repository access is restored

The worker could not write `.git`, resolve the configured origin host, authenticate `gh`, or access the repository through the GitHub connector. These commands were **not completed**. No feature branch, commit or PR exists yet. `PR.md` is prepared for review.

First confirm authenticated access and an existing remote `main` base. If the remote is empty, stop and have Kristian establish that base; do not put this implementation on `main` to bypass the PR requirement. If the base exists, incorporate it as the feature branch's history while preserving these untracked deliverables. Do not overwrite any remote files without comparing them.

Once on the intended feature branch with the correct base and all local deliverables preserved:

```sh
git status --short --branch
sh scripts/check.sh
git add -A
git commit -m 'Add M1 handoff and synthetic native feasibility probes'
git push -u origin k1997ernst/bra-27-m1-section-21-native-feasibility-spikes
gh pr create --repo kristian-ernst/fatfish --draft --base main \
  --head k1997ernst/bra-27-m1-section-21-native-feasibility-spikes \
  --title 'BRA-27: add handoff and M1.0 native feasibility probes' \
  --body-file spikes/M1.0/PR.md
```

No merge command is included. Replace stale publishing-status text in the findings with the actual commit/PR evidence once publication succeeds.
