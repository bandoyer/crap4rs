# crap4rs

CRAP scores for Rust — the sibling of
[crap4net](https://github.com/bandoyer/crap4net) and
[crap4rb](https://github.com/bandoyer/crap4rb), with the same formula, the
same bar, and the same CLI contract.

    CRAP(m) = complexity(m)² × (1 − coverage(m))³ + complexity(m)

Complexity is cyclomatic, computed per function from the source with
[`syn`](https://docs.rs/syn); coverage comes from an lcov tracefile (e.g.
`cargo llvm-cov --lcov`). A complex function earns its complexity back by
being tested; a simple one is cheap even untested.

## Usage

    cargo llvm-cov --workspace --lcov --output-path coverage/lcov.info
    crap4rs --lcov coverage/lcov.info src

    Options:
      --lcov <file>       lcov tracefile. Required; repeat to merge several
                          tracefiles (max hits per line).
      --threshold <n>     failure bar (default 6); any function above it fails
      --all               list every function, not just those above the threshold
      --json              machine-readable output

    Exit codes: 0 ok; 1 usage/input error, or no functions found; 2 functions
    above the threshold.

Source dirs default to the current directory; `target/`, `vendor/`,
`node_modules/`, `tmp/`, and `.git/` are skipped. Files that do not parse as
Rust are skipped with a warning.

## What counts as a decision

`if` (including `if let` and each `else if`), `while` / `while let`, `for`,
`&&`, `||`, `?`, `let … else`, and match arms. A catch-all arm (`_` or a bare
lowercase binding) is the `else` of a match and does not count; a unit-variant
arm (`None =>`) does, and a guard always adds one. Closures fold into their
enclosing function; nested `fn`s are scored separately. Code inside macro
invocations (`matches!`, `assert!`, …) is opaque to `syn` and adds no
complexity — coverage still sees it.

Function spans include the signature line: `llvm-cov` attributes the
function-entry count there, and unlike SimpleCov it only marks it covered when
the function actually runs.

## Install

    cargo install --path .
    # or: cargo build --release && ln -s "$PWD/target/release/crap4rs" ~/.local/bin/

## Development

    cargo test
    cargo llvm-cov --lcov --output-path coverage/lcov.info
    target/release/crap4rs --lcov coverage/lcov.info src   # dogfood: must exit 0
