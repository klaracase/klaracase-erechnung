# Contributing to klaracase-erechnung

Thank you for your interest in contributing to `klaracase-erechnung`.

## Contributor License Agreement (CLA)

`klaracase-erechnung` is dual-licensed under the GNU Affero General Public License v3 (`AGPL-3.0-only`) and a Commercial OEM License (`LICENSE-COMMERCIAL.md`) offered by SPARQ VENTURES UG (haftungsbeschränkt).

To ensure that SPARQ VENTURES UG (haftungsbeschränkt) retains the sole copyright required to maintain both the AGPLv3 open-source release and the Commercial OEM License cleanly:

- **Every external pull request requires a signed Contributor License Agreement (CLA)** granting SPARQ VENTURES UG (haftungsbeschränkt) copyright assignment / full dual-licensing rights over the submitted contribution.
- Pull requests cannot be merged until the CLA is completed and recorded.
- Before opening a larger PR, please open an issue or contact https://klaracase.de/support to request the CLA and align on scope.

## Technical Guidelines

1. **SPDX License Headers:** Every `.rs` file and C header (`.h`) must begin on line 1 with:
   ```rust
   // SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial
   ```
2. **Zero Copyleft Dependencies:** Do not add GPL, LGPL, AGPL, MPL, or non-permissive dependencies to `Cargo.toml`. All crate dependencies must remain permissive (MIT, Apache-2.0, BSD, Zlib, or ISC) so Commercial OEM licensing stays clean.
3. **Pure Rust & WASM Compatibility:** Core library code must compile cleanly for both native targets and `wasm32-unknown-unknown` without C/C++, Java, or Python runtime dependencies.
4. **Synthetic Test Data Only:** Never commit real invoices, customer names, tax IDs, or real bank IBANs. Use strictly fictional entities and well-known synthetic Mod-97 test IBANs.
5. **Quality Gates:** Before submitting a PR, verify all checks pass locally:
   ```bash
   cargo fmt --check
   cargo clippy --all-targets -- -D warnings
   cargo test
   ./scripts/build-wasm.sh
   ```
