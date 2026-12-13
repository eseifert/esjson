# Security Policy

esjson parses untrusted input on behalf of the programs that use it, so we treat security reports as the highest-priority kind of bug report.

## Reporting a vulnerability

**Please do not open a public issue for security problems.**

Report privately through either channel:

1. **GitHub private vulnerability reporting** (preferred): on the repository page, open *Security → Advisories → Report a vulnerability*.
2. **E-mail**: Erich Seifert <dev@erichseifert.de> — use the subject prefix `[esjson security]`.

Please include the esjson version (`esjson.__version__`, git commit), the Python version and build (`python -VV`, free-threaded or not), the platform, and a minimal input or script that reproduces the problem.

## What to expect

| Step | Target |
|---|---|
| Acknowledgement of your report | within 3 working days |
| Initial assessment (severity, affected versions) | within 10 working days |
| Fix or mitigation for critical/high issues | as fast as possible, normally within 30 days |
| Public advisory (GitHub Security Advisory + CVE where applicable) | together with the fixed release |

We follow coordinated disclosure: we will agree on a disclosure date with you, credit you in the advisory (unless you prefer otherwise), and never take legal action against good-faith research that respects this policy (no data destruction, no privacy violations, no service degradation for others).

## Supported versions

Until 1.0, only the latest release receives security fixes. From 1.0 on, the latest minor release line and the one before it are supported.

## Scope

In scope, for example:

- memory-safety issues (crashes, out-of-bounds access, use-after-free, double free) in `libesjson` or its Python bridge;
- inputs that make esjson accept or produce something stdlib `json` would not (parser differentials, key confusion, wrong numbers or strings);
- resource exhaustion that is disproportionate to the input size, or that bypasses the documented limits (nesting depth, integer digits);
- unsafe library loading (e.g. loading `libesjson` from an unexpected path).

Out of scope: bugs that require the attacker to already execute arbitrary code in the process (e.g. a malicious `default=` callback), and the expected memory use of building Python objects for a large, valid document — limit the input size in your application.

## Hardening measures

See [docs/security.md](docs/security.md) for the threat model and the measures esjson takes (memory-safe core with `#![forbid(unsafe_code)]`, iterative parser with depth limits, fuzzing, differential testing against the standard library, and more).
