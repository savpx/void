# Security Policy

## Supported versions

Only the latest published v1.0.x release is supported.

| Version | Supported |
| --- | --- |
| 1.0.x | Yes |

## Reporting a vulnerability

Please do not open a public issue for a security problem.

Use the repository's **Security** tab and choose **Report a vulnerability**
to send a private advisory to the maintainer. Include:

- the Void version,
- the Windows version,
- what you did and what happened,
- any relevant log output, with personal paths removed.

You can expect an initial reply within a few days. Please give the maintainer
a reasonable amount of time to fix the issue before disclosing it publicly.

## Scope

Void is a user-level Windows application. Issues that are especially relevant:

- a path outside the approved whitelist being scanned or deleted,
- permanent deletion that is not reported as permanent when the Recycle Bin
  cannot hold a file,
- an elevation or privilege-escalation path,
- reading or transmitting personal data,
- network access at runtime.

Please do not test against other people's machines or data.
