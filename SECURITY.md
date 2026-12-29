# Security policy

## Reporting a vulnerability

Report it privately through
[GitHub's security advisories](https://github.com/gotoel/termpeek/security/advisories/new).
Please do not open a public issue.

Say what an attacker can do, how to reproduce it, and which version and operating system you used.
You will get an answer as soon as possible; this is a small project without guaranteed response times.
You are credited in the advisory unless you prefer not to be.

## Supported versions

Only the latest release gets security fixes.

## What counts

Termpeek is meant to withstand hostile SSH servers, network attackers, hostile imported files and
links, and bugs in its own interface. [docs/threat-model.md](docs/threat-model.md) describes what it
defends against and what it does not (for example malware already running as you).

The code had internal reviews, but no independent audit.
