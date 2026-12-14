# Test fixtures

Archives that the tests cannot build themselves. Zip, 7z, tar, gz, bz2, xz and split
files are built inside `tests/extract.rs` with the format crates' writers; only RAR needs
committed files, because no Rust crate writes RAR.

## RAR fixtures the brief asks for: not present

The brief asks for three fixtures made once with an installed archiver that can write
RAR (`rar.exe`, or WinRAR's `Rar.exe`):

| File | Content | Password |
|---|---|---|
| `plain.rar` | `plain.txt` holding `plain rar` | none |
| `secret.rar` | any small file | `secret` |
| `two.part1.rar`, `two.part2.rar` | one file split over two volumes | none |

The machine these tests were written on has no such archiver (searched: `rar.exe` and
`Rar.exe` on `PATH` and under `C:\Program Files`, `C:\Program Files (x86)` and the user's
local programs; 7-Zip is installed but cannot write RAR), and nothing was downloaded. The
tests that need these files are `#[ignore]` with a reason naming the missing file:
`extracts_rar_plain_fixture`, `extracts_rar_in_two_parts`, `rar_password_secret_fixture`.

To add them with WinRAR's console `Rar.exe` (run inside `crates/core/tests/fixtures`):

```text
echo|set /p="plain rar" > plain.txt
Rar.exe a -ep plain.rar plain.txt
Rar.exe a -ep -psecret secret.rar plain.txt
Rar.exe a -ep -v20k -m0 two.rar big.bin    (big.bin: any file of about 30 kB)
del plain.txt big.bin
```

`-v20k` makes `two.part1.rar` and `two.part2.rar`; then remove the `#[ignore]` lines.

## RAR fixtures that are present

Two real RAR files are copied unchanged from the test data of the `unrar` crate, version
0.5.8 (`MIT OR Apache-2.0`), as it sits in the cargo registry after `cargo add unrar`
(`~/.cargo/registry/src/*/unrar-0.5.8/data/`); nothing extra was downloaded:

| File here | Original | Content | Password |
|---|---|---|---|
| `unrar-crate-version.rar` | `data/version.rar` | `VERSION` holding `unrar-0.4.0` | none |
| `unrar-crate-crypted.rar` | `data/crypted.rar` | `.gitignore` holding `target\nCargo.lock\n` | `unrar` |

They give the RAR path real coverage for a plain archive and for password handling
(`extracts_rar`, `rar_passwords_are_tried_in_order`). A multi-volume RAR is not covered by
any real file.
