# Golden output parity

Golden fixtures are frozen, reviewed snapshots of the TypeScript CLI (`--json`
contract and generated Terraform files). They are the shared parity corpus for
the TypeScript and Rust CLIs.

Each case in `cases.json` records `id` and `args`. Paths are relative to the
repository root. Cases containing `{out}` run against a fresh temporary output
directory; generated files are stored under `files/` by relative path, and the
temporary path is never recorded.

Each golden directory contains:

- `stdout.txt`, `stderr.txt`, `exit.txt` — exact output bytes and exit code
- `files/` — generated output tree when the case writes files

## Corpus coverage

`cases.json` contains 78 cases:

- **60 standard generation cases** covering scenarios `C01`–`C20` from
  `tests/scenarios/catalog.ts` across all three providers (`aws`, `gcp`,
  `azure`), using deterministic IDs `generate-<fixture-slug>-<provider>`. The
  five pre-existing standard cases (`generate-single-web-aws`,
  `generate-web-db-redis-aws`, `generate-frontend-api-db-gcp`,
  `generate-multi-service-azure`, `generate-build-only-aws`) are preserved;
  the remaining 55 combinations were added with `--budget balanced --name demo
  --no-interview --out {out} --json`.
- **9 analyze cases** covering `analyze` JSON output, including missing input,
  invalid shape, bad YAML, unknown provider, and edge fixtures.
- **9 generate error/usage cases**: the 6 pre-existing error/usage cases
  (missing file, invalid shape, unknown provider, unknown budget, malformed
  usage, unsupported `--json` interview) plus 3 added edge failures: invalid
  port (`E05`), invalid sizing (`E13`), and label collision (`E15`).

Failure scenarios `E23` (unreadable input) and `E24` (unwritable output) and
the malformed YAML `generate` variant (`E01`) are not added directly: the
unreadable/unwritable failures need special filesystem setup outside the
manifest, and malformed YAML is already covered by `analyze-bad-yaml`
(avoiding a second parser-prose normalization).

Run checks (never modifies goldens):

```sh
node scripts/golden-parity.mjs --runner ts
node scripts/golden-parity.mjs --runner ts --filter analyze-
node scripts/golden-parity.mjs --runner rust --rust-bin rust/target/release/dodeploy
```

Update baselines only as an explicit maintainer action after reviewing the
diff:

```sh
node scripts/golden-parity.mjs --runner ts --update
```

`--update` is refused for the Rust runner. CI runs checks only and never
auto-blesses goldens. Both runners compare against the same corpus and the same
golden tree.

Intentional parity differences are excluded from this corpus: environment- and
runtime-dependent `doctor` checks (including Terraform availability), help,
banner, version, and interactive TTY behavior.

One documented normalization applies to `analyze-bad-yaml`: YAML parser prose
after the `invalid YAML: ` prefix differs between the TS (`yaml`) and Rust
(`serde_yaml_ng`) libraries, so the comparator normalizes only that diagnostic
message while still requiring identical code, stage, severity, status, and exit
code. Every other field and case is compared byte-for-byte.
