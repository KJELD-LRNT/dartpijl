# Security policy

Dartpijl holds participants' names, e-mail addresses and passwords, and it is
reachable from the internet. Security reports are taken seriously and handled
privately.

## Reporting a vulnerability

**Please don't open a public issue.** Report it privately through GitHub:

1. Go to the [Security tab](https://github.com/KJELD-LRNT/dartpijl/security) of the repository.
2. Choose **Report a vulnerability**. Only the maintainers can see what you write.

Please include:

- the version (`dartpijl --version`) and how it is installed
- what an attacker can do, and the steps to reproduce it
- anything you already know about a fix

You can expect an acknowledgement within a week (faster during the
tournament), then an assessment and a fix in a new release. You will be
credited in the release notes unless you prefer not to be.

## Supported versions

Only the **latest release** gets security fixes. Updating is running
`install.sh` again, see [deploy/INSTALL.md](deploy/INSTALL.md).

## Scope and design

The public part runs **behind a reverse proxy without SSO** (participants have
no proxy account); the admin area is served on the same address and only to
logged-in accounts with admin rights. The following are by design, not
vulnerabilities:

- `GET /healthz` answers without a login
- `/login` and `/invite/<token>` are public; registration needs a valid invite
- `/admin` is reachable from the internet; it needs an admin login (403 otherwise)

Defences you can rely on:

- argon2 password hashes; invite, reset and session tokens stored hashed
- password reset only through a one-time link an admin makes (24 hours),
  which ends all sessions of that account
- login protection: account lockout after 5 failures and IP block after 20
  within 15 minutes, per-IP rate limiting, a log of every attempt; the client
  IP is taken from `X-Forwarded-For` only when the peer is a trusted proxy
- CSRF tokens on every form, HttpOnly/SameSite session cookies
- a strict Content Security Policy without inline scripts, `frame-ancestors
  'none'`, `nosniff`, a Permissions-Policy, and HSTS with `cookie_secure`
- deadlines, match locks and visibility enforced on the server
- an audit log of admin changes to results

Reports about any of these are very welcome.
