# Security Policy

imapx handles your mailbox credentials, so reports about authentication,
credential handling, TLS, or anything that could leak message data or secrets
are taken seriously.

## Supported versions

Only the latest release on the `main` branch is supported.

## Reporting a vulnerability

Please **do not open a public issue** for a security vulnerability.

Email the maintainer directly: <kiessler@inceedo.com>.

Please include:

- A short description of the issue.
- Steps to reproduce, ideally a minimal repro.
- Affected version(s).
- If you have a suggested fix, that is welcome too.

You will receive an acknowledgement within a few days. We aim to confirm,
fix, and release a patch promptly, and to credit reporters (unless you prefer
to stay anonymous).

## Scope

- Credential handling (`auth.command`, `auth.env`, `auth.file`, keyring), for
  both `imapx` and `smtpx`.
- TLS/connection security and certificate validation.
- Anything that could expose passwords, message bodies, or headers.
- Command injection via mailbox names, patterns, addresses, or config values.
- SMTP sending (`smtpx`): message content, headers, and transport.

Out of scope: usability bugs and feature requests (use the issue tracker).
