# Contributing

Bug reports, ideas and pull requests are welcome. For anything larger than a fix, open an issue first
so we can agree on the approach.

## Getting started

1. Set up the tools: [docs/development.md](docs/development.md).
2. Read [docs/architecture.md](docs/architecture.md) for where things live.
3. Read [docs/security-requirements.md](docs/security-requirements.md). A change that breaks one of
   those rules is not merged.

## Pull requests

- Keep each one to a single change.
- Add tests next to the code. New parsers of untrusted input also need a property test, and a target
  in `fuzz/`.
- Run the checks listed in the development guide. CI runs the same ones on Linux, Windows and macOS.
- New dependencies need a reason. Say in the pull request why the standard library or an existing
  dependency is not enough.
- Interface text is short, plain English. Say what happens, not how it works inside.
- Never put real host names, addresses, user names or keys in code, tests, screenshots or issues.

## License

Your contribution is licensed under MIT and Apache-2.0, like the rest of the project, without
additional terms.
