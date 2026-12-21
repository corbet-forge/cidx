# Forge push guard: the ONE source of the patterns (sourced with `.` by ai-attribution and secret-scan; never executed).
# POSIX sh, ERE for grep -E / awk. Copies elsewhere (such as a commit hook's attribution check) are not allowed to drift:
# ci/check-guard-patterns.sh fails when a consumer's literal differs from ai_pat below. Pattern data only, no code, no secrets.

# --- AI attribution (trailers and markers that credit an AI tool) -------------------------------------------------------------------------------------------
ai_pat='^[[:space:]]*co-authored-by:.*(claude|anthropic|codex|openai|gpt|copilot|gemini|cursor|aider|opencode)|^[[:space:]]*claude-session:|generated with \[?claude|noreply@anthropic\.com|^[[:space:]]*🤖'
ai_branch='^refs/heads/(claude|chatgpt|openai|codex|copilot|gemini|cursor|aider|opencode|devin|jules|ai)[-/]'

# --- secret-scan ---------------------------------------------------------------------------------------------------------------------------------------
# THE rollout switch, per class: the classes named here REJECT the push, every other class only WARNS (the finding is printed to the pusher and the push is accepted).
# Classes: strict, token, generic (the rule classes below), path (the forbidden file names), yaml (a new secrets YAML without ENC[).
# Step 1 of the rollout: keys, fixed-shape tokens and forbidden file names reject; the keyword rule (generic) and the new-YAML rule warn until their
# false-positive rate is counted from the findings log (guard/findings.log below the guard directory; see secret-scan).
# A scanner FAULT (this file missing or broken, a git error, a bad regex) rejects the push in EVERY case (fail closed).
# Tests only: SECRET_SCAN_MODE=enforce|warn overrides it (all classes reject | none rejects); SECRET_SCAN_ENFORCE='<classes>' overrides it with a list.
secret_scan_enforce='strict token path'

# Marker that waives one line (same line or the line above): `# push-guard: allow <reason>`.
allow_marker='push-guard: allow'
# Declared commits that skip the scan (full 40-hex SHAs, one per line); the emergency bypass, a reviewed commit to this repository.
allow_sha_file=secret-scan-allow.list
# Per-repo allowlist read from the pushed tip: lines `path-glob [rule-id]`. Never applies to class `strict`.
repo_allow_file=.push-guard-allow

# Findings log (one line per finding, never a value): the file below the guard directory; the deployment creates it world-writable and echoes new lines to its log.
findings_log=findings.log

# Rules: `id class regex`. class strict = a private key or equivalent, never waived by a .push-guard-allow entry or a fixture path, ONLY by the inline marker (for a fixture PEM); class token = a fixed shape;
# class generic = a keyword assignment, matched on the lower-cased line (so write the regex in lower case), needs >= 10 distinct characters and a digit in
# the value (a code expression such as settings.x_secret.clone() has none), is not a kebab-case resource name, a dotted code expression (c.env.x_secret,) or SealedSecret ciphertext, and the line is <= 500 characters, and is skipped under testdata/ and fixtures/.
secret_rules='private-key strict -{5}BEGIN ([A-Z0-9]+ )*PRIVATE KEY( BLOCK)?-{5}
age-key strict AGE-SECRET-KEY-(PQ-)?[1][0-9A-Z]{50,}
github-token strict (gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{50,})
aws-key token (AKIA|ASIA)[0-9A-Z]{16}
google-api-key token AIza[0-9A-Za-z_-]{35}
slack-token token xox[abprs]-[0-9A-Za-z-]{10,}
stripe-key token (sk|rk)_live_[0-9A-Za-z]{20,}
generic-secret generic (password|passwd|secret|api_?key|token)[[:space:]]*[:=][[:space:]]*[^a-z0-9$<{(+/_.[:space:]-]?[a-z0-9+/_.-]{20,}'

# File names that must never be committed (matched on "/" + path): .env (not .env.example/.sample/.template), unencrypted private key files, key stores.
secret_path_pat='/(\.env(\.[^/]*)?|id_(rsa|dsa|ecdsa|ed25519)|[^/]*\.(p12|pfx|kdbx))$'  # .pem is not listed: public certificates and CA bundles use it; a private key in one is caught by the private-key rule
secret_path_ok='/\.env\.(example|sample|template|dist)$'
# A NEW YAML file named like this must be sops-encrypted (a modification adds too few lines to judge; the content rules still apply): it has to add a line with ENC[ (or declare a `kind:` other than Secret: SealedSecret, ExternalSecret, ksops generator, ArgoCD Application carry no value; a plain `kind: Secret` is still flagged).
# Known gap: a pure rename adds no line, so git emits no +++ header and the file-name rules do not see it.
secret_yaml_pat='/(secrets?[^/]*|secrets?/[^/]*)\.ya?ml$'
