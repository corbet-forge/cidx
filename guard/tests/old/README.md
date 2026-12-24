# The shell suite of the old hooks

`secret-scan.test.sh` is the test suite of the shell guards this crate replaced, as it stood at the
last commit that touched it in the deployment repository, with edits that only keep the repository
free of deployment names: the guard directory in the first comment and in the `guard=` line is
`guard`, and a date in one comment is dropped. `tests/old_suite.rs` runs it against the program.
`tests/data/` holds the policy data it needs (`patterns.sh` without the names and dates of its
comments, an allow list, a moved-from list with one neutral line).
The check of a work file that cannot be written is left out: it fakes `mktemp`, and the program writes no work file.
