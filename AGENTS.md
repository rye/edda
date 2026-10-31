# Working agreements

## Formatting

- Use tabs for code indentation. Preserve syntactically required whitespace and
  indentation inside literal data.
- Rust formatting uses the checked-in `rustfmt.toml` (`hard_tabs = true`). Run
  `cargo fmt --all` after Rust edits.

## Server ownership

- Do not start or restart a server without the user's explicit consent.
- The user manages the running Edda server and can restart it themselves.
- Build and test authorized changes, then report when the user's server needs
  a restart. Do not activate changes by launching a replacement server, including
  in an agent-owned terminal or background session.
- Do not stop a running server unless the user explicitly asks.
