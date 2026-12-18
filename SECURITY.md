# Security policy

ECHOFORGE is a pre-release, local-first application. Security and privacy reports are taken seriously.

## Supported versions

Only the latest commit on `main` is supported. There are no public releases yet.

## Reporting a vulnerability

- Do **not** open a public issue, discussion or pull request for a vulnerability or privacy bug.
- Use this repository's **Security → Report a vulnerability** (GitHub private vulnerability reporting) to contact the maintainers privately.
- Include: affected version/commit, platform, minimal reproduction, impact, and any suggested fix. Do not attach a real database, real workspace paths, tokens, credentials or personal data. Use synthetic paths like `C:\work\synthetic-demo` or `/tmp/synthetic`.
- You should receive an acknowledgement and a plan within a reasonable time. Please allow time for a fix before public disclosure.

## In scope

- Enrollment safety bypasses (enrolling a home directory, filesystem root, network share, or non-fixed drive where checks are claimed).
- Escape from the enrolled root via symlink/junction handling or future observation code.
- Unintended collection or persistence of file contents, secrets, environment variables, clipboard, keystrokes or network activity.
- Workspace content causing code execution.
- `workspace forget` modifying or deleting files in the workspace.
- Data loss or silent schema/history destruction during migrations.
- Injection or spoofing in CLI output/JSON contract that misleads automation.
- Supply-chain issues in dependencies pinned by `Cargo.lock`.

Documented limitations (for example, Unix mount classification not implemented in M1, no at-rest encryption, local attackers with write access to the data directory) are tracked in `docs/THREAT_MODEL.md` and `KNOWN` sections of docs; reports that improve them are still welcome.

## What not to include

Private workspace names, absolute paths containing your username, database files, tokens, API keys or passwords. Replace them with synthetic examples. `docs/THREAT_MODEL.md` lists mitigations and residual risks; `docs/PRIVACY.md` lists exactly what is stored.
