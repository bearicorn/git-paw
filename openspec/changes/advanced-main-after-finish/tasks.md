## 1. Helper

- [x] 1.1 `sweep.sh advanced-main` accepts `--sha <sha>` (and `--sha=<sha>`) and publishes it as `merged_sha` without resolving the branch
- [x] 1.2 Usage text in the header and `help` names the option
- [x] 1.3 Test: a deleted branch with `--sha` publishes that tip; without it the helper still refuses

## 2. Skill

- [x] 2.1 The merge step says `finish` already announced the merge and passes the reported `target_tip` with `--sha`
