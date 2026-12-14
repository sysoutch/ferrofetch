# Third-party notices

## UnRAR

RAR archives are unpacked with the UnRAR library by Alexander L. Roshal, compiled into
the engine through the crates `unrar` 0.5.8 and `unrar_sys` 0.5.8 (both `MIT OR
Apache-2.0` for their own Rust code; `unrar_sys` vendors the UnRAR source). The UnRAR
source is not MIT or Apache licensed: it is distributed under its own licence, which
follows unchanged as it ships in `unrar_sys` 0.5.8 (`vendor/unrar/license.txt`).
Ferrofetch uses the UnRAR source as `unrar_sys` vendors it (with that crate's small
build patches, which its `vendor/patches.txt` names), only to read RAR archives; it cannot
create them.

```text
 ******    *****   ******   UnRAR - free utility for RAR archives
 **   **  **   **  **   **  ~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~
 ******   *******  ******    License for use and distribution of
 **   **  **   **  **   **   ~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~
 **   **  **   **  **   **         FREE portable version
                                   ~~~~~~~~~~~~~~~~~~~~~

      The source code of UnRAR utility is freeware. This means:

   1. All copyrights to RAR and the utility UnRAR are exclusively
      owned by the author - Alexander Roshal.

   2. UnRAR source code may be used in any software to handle
      RAR archives without limitations free of charge, but cannot be
      used to develop RAR (WinRAR) compatible archiver and to
      re-create RAR compression algorithm, which is proprietary.
      Distribution of modified UnRAR source code in separate form
      or as a part of other software is permitted, provided that
      full text of this paragraph, starting from "UnRAR source code"
      words, is included in license, or in documentation if license
      is not available, and in source code comments of resulting package.

   3. The UnRAR utility may be freely distributed. It is allowed
      to distribute UnRAR inside of other software packages.

   4. THE RAR ARCHIVER AND THE UnRAR UTILITY ARE DISTRIBUTED "AS IS".
      NO WARRANTY OF ANY KIND IS EXPRESSED OR IMPLIED.  YOU USE AT 
      YOUR OWN RISK. THE AUTHOR WILL NOT BE LIABLE FOR DATA LOSS, 
      DAMAGES, LOSS OF PROFITS OR ANY OTHER KIND OF LOSS WHILE USING
      OR MISUSING THIS SOFTWARE.

   5. Installing and using the UnRAR utility signifies acceptance of
      these terms and conditions of the license.

   6. If you don't agree with terms of the license you must remove
      UnRAR files from your storage devices and cease to use the
      utility.

      Thank you for your interest in RAR and UnRAR.


                                            Alexander L. Roshal
```

## Test fixtures from the `unrar` crate

`crates/core/tests/fixtures/unrar-crate-version.rar` and `unrar-crate-crypted.rar` are
copies of `data/version.rar` and `data/crypted.rar` from the `unrar` 0.5.8 crate
(`MIT OR Apache-2.0`), used only by the tests. See `crates/core/tests/fixtures/README.md`.

## Archive crates

The other formats use these crates, at the versions in `Cargo.lock`: `zip` 9.9.0 (MIT),
`sevenz-rust2` 0.28.0 (Apache-2.0), `tar` 0.4.46, `flate2` 1.1.11, `bzip2` 0.6.1 (each
MIT OR Apache-2.0) and `xz2` 0.1.7 (MIT/Apache-2.0, building liblzma from source through
`lzma-sys`). None was swapped for another crate.

## Crates under the Mozilla Public License 2.0

Five of the crates listed below are licensed under the MPL-2.0: `cssparser`,
`cssparser-macros`, `dtoa-short`, `selectors` (used to read links out of web pages) and
`option-ext` (used to find the system's folders). Ferrofetch uses them unchanged, at the
versions in the list. Their source code, with the licence text, is available from
crates.io at exactly those versions (`https://crates.io/crates/<name>/<version>`, or
`cargo vendor` in this repository); the licence itself is at
`https://www.mozilla.org/MPL/2.0/`.

## C and C++ libraries compiled in

Some crates carry the source of a library written in C or C++ and compile it into the
app. Each crate's own licence expression (in the list below) covers its Rust code; the
library inside comes under its own terms, whose text ships in the crate's source at the
place named here.

| Library | For | Comes with crate | Licence | Licence text in the crate's source |
| --- | --- | --- | --- | --- |
| UnRAR | unpacking RAR archives | `unrar_sys` 0.5.8 | UnRAR licence (see the top of this file) | `vendor/unrar/license.txt` |
| SQLite | the list database | `libsqlite3-sys` 0.41.0 (`rusqlite`, feature `bundled`) | public domain | the header of `sqlite3/sqlite3.c` |
| liblzma (XZ Utils 5.2) | unpacking `.xz` and `.tar.xz` | `lzma-sys` 0.1.20 (`xz2`), built from source where the system has no liblzma | public domain; a few build files under other terms that are not compiled in | `xz-5.2/COPYING` |
| Zstandard | Zstandard entries of ZIP archives | `zstd-sys` 2.2.0+zstd.1.6.0 (`zstd`, from `zip`) | BSD-3-Clause (offered as BSD or GPL-2.0; taken under BSD) | `zstd/LICENSE` |
| AWS-LC | the cryptography of the TLS library `rustls` (HTTPS) | `aws-lc-sys` 0.48.0 (`aws-lc-rs`) | ISC, Apache-2.0, MIT and BSD-3-Clause, each for the parts of that origin (AWS-LC itself, BoringSSL, OpenSSL and others) | `aws-lc/LICENSE` |

The lock file also holds `ring` 0.17.14 (`Apache-2.0 AND ISC`, with C and assembly code
from BoringSSL; texts in its `LICENSE`, `LICENSE-BoringSSL` and `LICENSE-other-bits`),
which `rustls-webpki` and `quinn-proto` can use in place of AWS-LC.

The other compression code is Rust: `flate2` works through `zlib-rs` and `miniz_oxide`,
`bzip2` through `libbz2-rs-sys` (a Rust port of bzip2 under the bzip2 licence),
`sevenz-rust2` through `lzma-rust2` and `ppmd-rust`, and `brotli` is a Rust port.

On Linux the app uses the system's own GTK, WebKitGTK and D-Bus libraries, and on every
system the web view the system provides; those are not part of the installers.

## Every third-party crate

Ferrofetch is built from the Rust crates below, at exactly these versions
(`Cargo.lock`). This is every crate that reaches what is shipped: all crates the app
and the page compiled into it depend on, directly or through other crates, for building
or at run time, on Windows, Linux and macOS together (a single installer contains only
the crates for its system). Each crate's licence text is in its source, which
`cargo vendor` or its page on crates.io gives at the listed version. The list is
generated; `python scripts/third_party_notices.py` regenerates it from
`cargo metadata --locked` after any change of dependencies.

<!-- crate list: generated by scripts/third_party_notices.py, do not edit by hand -->

672 crates, by licence expression:

- `MIT OR Apache-2.0`: 301
- `MIT`: 169
- `Apache-2.0 OR MIT`: 59
- `MIT/Apache-2.0`: 23
- `Unicode-3.0`: 18
- `Zlib OR Apache-2.0 OR MIT`: 18
- `Zlib`: 8
- `Apache-2.0`: 7
- `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT`: 5
- `BSD-3-Clause`: 5
- `ISC`: 5
- `MIT OR Apache-2.0 OR Zlib`: 5
- `MPL-2.0`: 5
- `Unlicense OR MIT`: 5
- `Apache-2.0/MIT`: 4
- `Apache-2.0 OR ISC OR MIT`: 3
- `BSL-1.0`: 3
- `BSD-2-Clause OR Apache-2.0 OR MIT`: 2
- `BSD-3-Clause OR Apache-2.0`: 2
- `BSD-3-Clause OR MIT OR Apache-2.0`: 2
- `CC0-1.0 OR MIT-0 OR Apache-2.0`: 2
- `MIT OR Apache-2.0 OR LGPL-2.1-or-later`: 2
- `MIT OR Zlib OR Apache-2.0`: 2
- `Unlicense/MIT`: 2
- `(MIT OR Apache-2.0) AND Unicode-3.0`: 1
- `0BSD OR MIT OR Apache-2.0`: 1
- `Apache-2.0 / MIT`: 1
- `Apache-2.0 AND ISC`: 1
- `Apache-2.0 AND MIT`: 1
- `Apache-2.0 WITH LLVM-exception`: 1
- `BSD-3-Clause AND BSD-2-Clause`: 1
- `BSD-3-Clause AND MIT`: 1
- `BSD-3-Clause/MIT`: 1
- `CC0-1.0`: 1
- `CC0-1.0 OR MIT-0`: 1
- `CDLA-Permissive-2.0`: 1
- `ISC AND (Apache-2.0 OR ISC)`: 1
- `ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0)`: 1
- `bzip2-1.0.6`: 1

| Crate | Version | Licence |
| --- | --- | --- |
| `adler2` | 2.0.1 | `0BSD OR MIT OR Apache-2.0` |
| `aes` | 0.9.4 | `MIT OR Apache-2.0` |
| `aho-corasick` | 1.1.5 | `Unlicense OR MIT` |
| `alloc-no-stdlib` | 3.0.0 | `BSD-3-Clause` |
| `alloc-stdlib` | 0.3.0 | `BSD-3-Clause` |
| `android_system_properties` | 0.1.7 | `MIT OR Apache-2.0` |
| `any_spawner` | 0.3.0 | `MIT` |
| `anyhow` | 1.0.105 | `MIT OR Apache-2.0` |
| `apple-native-keyring-store` | 1.0.3 | `MIT OR Apache-2.0` |
| `arboard` | 3.7.0 | `MIT OR Apache-2.0` |
| `async-broadcast` | 0.7.2 | `MIT OR Apache-2.0` |
| `async-channel` | 2.5.0 | `Apache-2.0 OR MIT` |
| `async-executor` | 1.14.1 | `Apache-2.0 OR MIT` |
| `async-io` | 2.6.0 | `Apache-2.0 OR MIT` |
| `async-lock` | 3.5.0 | `Apache-2.0 OR MIT` |
| `async-once-cell` | 0.5.4 | `MIT OR Apache-2.0` |
| `async-process` | 2.6.0 | `Apache-2.0 OR MIT` |
| `async-recursion` | 1.2.0 | `MIT OR Apache-2.0` |
| `async-signal` | 0.2.15 | `Apache-2.0 OR MIT` |
| `async-task` | 4.8.0 | `Apache-2.0 OR MIT` |
| `async-trait` | 0.1.92 | `MIT OR Apache-2.0` |
| `atk` | 0.19.0 | `MIT` |
| `atk-sys` | 0.19.0 | `MIT` |
| `atomic-waker` | 1.1.2 | `Apache-2.0 OR MIT` |
| `attribute-derive` | 0.11.0 | `MIT OR Apache-2.0` |
| `attribute-derive-macro` | 0.11.0 | `MIT` |
| `autocfg` | 1.5.1 | `Apache-2.0 OR MIT` |
| `aws-lc-rs` | 1.20.0 | `ISC AND (Apache-2.0 OR ISC)` |
| `aws-lc-sys` | 0.48.0 | `ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0)` |
| `base16` | 0.2.1 | `CC0-1.0` |
| `base64` | 0.21.7 | `MIT OR Apache-2.0` |
| `base64` | 0.22.1 | `MIT OR Apache-2.0` |
| `base64` | 0.23.1 | `MIT OR Apache-2.0` |
| `bit-set` | 0.11.1 | `Apache-2.0 OR MIT` |
| `bit-vec` | 0.10.2 | `Apache-2.0 OR MIT` |
| `bitflags` | 2.13.2 | `MIT OR Apache-2.0` |
| `block-buffer` | 0.10.4 | `MIT OR Apache-2.0` |
| `block-buffer` | 0.12.2 | `MIT OR Apache-2.0` |
| `block-padding` | 0.4.2 | `MIT OR Apache-2.0` |
| `block2` | 0.6.2 | `MIT` |
| `blocking` | 1.7.0 | `Apache-2.0 OR MIT` |
| `brotli` | 9.1.5 | `BSD-3-Clause AND MIT` |
| `brotli-decompressor` | 6.4.2 | `BSD-3-Clause/MIT` |
| `bumpalo` | 3.20.4 | `MIT OR Apache-2.0` |
| `bytemuck` | 1.25.2 | `Zlib OR Apache-2.0 OR MIT` |
| `byteorder` | 1.5.1 | `Unlicense OR MIT` |
| `byteorder-lite` | 0.1.0 | `Unlicense OR MIT` |
| `bytes` | 1.12.2 | `MIT` |
| `bzip2` | 0.6.1 | `MIT OR Apache-2.0` |
| `cairo-rs` | 0.22.11 | `MIT` |
| `cairo-sys-rs` | 0.22.9 | `MIT` |
| `camino` | 1.2.6 | `MIT OR Apache-2.0` |
| `cargo-platform` | 0.3.3 | `MIT OR Apache-2.0` |
| `cargo_metadata` | 0.23.1 | `MIT` |
| `cargo_toml` | 1.0.1 | `Apache-2.0 OR MIT` |
| `cbc` | 0.2.1 | `MIT OR Apache-2.0` |
| `cc` | 1.14.0 | `MIT OR Apache-2.0` |
| `cesu8` | 1.1.0 | `Apache-2.0/MIT` |
| `cfb` | 0.14.0 | `MIT` |
| `cfg-expr` | 0.20.11 | `MIT OR Apache-2.0` |
| `cfg-if` | 1.0.5 | `MIT OR Apache-2.0` |
| `cfg_aliases` | 0.2.2 | `MIT` |
| `chacha20` | 0.10.2 | `MIT OR Apache-2.0` |
| `chrono` | 0.4.46 | `MIT OR Apache-2.0` |
| `cipher` | 0.5.2 | `MIT OR Apache-2.0` |
| `clipboard-win` | 5.5.0 | `BSL-1.0` |
| `cmake` | 0.1.58 | `MIT OR Apache-2.0` |
| `cmov` | 0.5.4 | `Apache-2.0 OR MIT` |
| `codee` | 0.3.5 | `MIT OR Apache-2.0` |
| `collection_literals` | 1.0.3 | `MIT` |
| `combine` | 4.6.10 | `MIT` |
| `concurrent-queue` | 2.5.0 | `Apache-2.0 OR MIT` |
| `config` | 0.15.27 | `MIT OR Apache-2.0` |
| `console_error_panic_hook` | 0.1.7 | `Apache-2.0/MIT` |
| `const-oid` | 0.10.3 | `Apache-2.0 OR MIT` |
| `const-str` | 1.1.0 | `MIT` |
| `const_format` | 0.2.37 | `Zlib` |
| `const_format_proc_macros` | 0.2.37 | `Zlib` |
| `const_str_slice_concat` | 0.1.0 | `MIT` |
| `constant_time_eq` | 0.6.2 | `CC0-1.0 OR MIT-0 OR Apache-2.0` |
| `convert_case` | 0.11.0 | `MIT` |
| `convert_case` | 0.6.0 | `MIT` |
| `convert_case_extras` | 0.2.0 | `MIT` |
| `cookie` | 0.18.4 | `MIT OR Apache-2.0` |
| `core-foundation` | 0.10.1 | `MIT OR Apache-2.0` |
| `core-foundation-sys` | 0.8.7 | `MIT OR Apache-2.0` |
| `core-graphics` | 0.25.0 | `MIT OR Apache-2.0` |
| `core-graphics-types` | 0.2.0 | `MIT OR Apache-2.0` |
| `cpubits` | 0.1.1 | `MIT OR Apache-2.0` |
| `cpufeatures` | 0.2.17 | `MIT OR Apache-2.0` |
| `cpufeatures` | 0.3.2 | `MIT OR Apache-2.0` |
| `crc32fast` | 1.5.6 | `MIT OR Apache-2.0` |
| `crossbeam-channel` | 0.5.17 | `MIT OR Apache-2.0` |
| `crossbeam-utils` | 0.8.23 | `MIT OR Apache-2.0` |
| `crunchy` | 0.2.4 | `MIT` |
| `crypto-common` | 0.1.7 | `MIT OR Apache-2.0` |
| `crypto-common` | 0.2.2 | `MIT OR Apache-2.0` |
| `cssparser` | 0.38.0 | `MPL-2.0` |
| `cssparser-macros` | 0.7.1 | `MPL-2.0` |
| `ctor` | 1.0.14 | `Apache-2.0 OR MIT` |
| `ctutils` | 0.4.9 | `Apache-2.0 OR MIT` |
| `darling` | 0.24.1 | `MIT` |
| `darling_core` | 0.24.1 | `MIT` |
| `darling_macro` | 0.24.1 | `MIT` |
| `dbus` | 0.9.12 | `Apache-2.0/MIT` |
| `deflate64` | 0.1.12 | `MIT` |
| `deranged` | 0.5.9 | `MIT OR Apache-2.0` |
| `derive-where` | 1.7.0 | `MIT OR Apache-2.0` |
| `derive_more` | 2.1.1 | `MIT` |
| `derive_more-impl` | 2.1.1 | `MIT` |
| `digest` | 0.10.7 | `MIT OR Apache-2.0` |
| `digest` | 0.11.3 | `MIT OR Apache-2.0` |
| `dirs` | 7.0.0 | `MIT OR Apache-2.0` |
| `dirs-sys` | 0.5.0 | `MIT OR Apache-2.0` |
| `dispatch2` | 0.3.1 | `Zlib OR Apache-2.0 OR MIT` |
| `displaydoc` | 0.2.7 | `MIT OR Apache-2.0` |
| `dlopen2` | 0.8.2 | `MIT` |
| `dlopen2_derive` | 0.4.3 | `MIT` |
| `dom_query` | 0.30.0 | `MIT` |
| `downcast-rs` | 1.2.1 | `MIT/Apache-2.0` |
| `dpi` | 0.1.2 | `Apache-2.0 AND MIT` |
| `drain_filter_polyfill` | 0.1.3 | `MIT OR Apache-2.0` |
| `dtoa` | 1.0.11 | `MIT OR Apache-2.0` |
| `dtoa-short` | 0.3.5 | `MPL-2.0` |
| `dunce` | 1.0.5 | `CC0-1.0 OR MIT-0 OR Apache-2.0` |
| `dyn-clone` | 1.0.20 | `MIT OR Apache-2.0` |
| `ego-tree` | 0.11.1 | `ISC` |
| `either` | 1.19.0 | `MIT OR Apache-2.0` |
| `either_of` | 0.1.9 | `MIT` |
| `embed-resource` | 3.0.12 | `MIT` |
| `embed_plist` | 1.2.2 | `MIT OR Apache-2.0` |
| `endi` | 1.1.1 | `MIT` |
| `enumflags2` | 0.7.12 | `MIT OR Apache-2.0` |
| `enumflags2_derive` | 0.7.12 | `MIT OR Apache-2.0` |
| `equivalent` | 1.0.3 | `Apache-2.0 OR MIT` |
| `erased` | 0.1.2 | `MIT` |
| `erased-serde` | 0.4.11 | `MIT OR Apache-2.0` |
| `errno` | 0.3.15 | `MIT OR Apache-2.0` |
| `error-code` | 3.4.0 | `BSL-1.0` |
| `event-listener` | 5.4.2 | `Apache-2.0 OR MIT` |
| `event-listener-strategy` | 0.5.4 | `Apache-2.0 OR MIT` |
| `fallible-iterator` | 0.3.0 | `MIT/Apache-2.0` |
| `fallible-streaming-iterator` | 0.1.9 | `MIT/Apache-2.0` |
| `fastrand` | 2.5.0 | `Apache-2.0 OR MIT` |
| `fax` | 0.2.7 | `MIT` |
| `fdeflate` | 0.3.7 | `MIT OR Apache-2.0` |
| `field-offset` | 0.3.6 | `MIT OR Apache-2.0` |
| `filetime` | 0.2.30 | `MIT/Apache-2.0` |
| `find-msvc-tools` | 0.1.18 | `MIT OR Apache-2.0` |
| `fixedbitset` | 0.5.9 | `MIT OR Apache-2.0` |
| `flate2` | 1.1.11 | `MIT OR Apache-2.0` |
| `fnv` | 1.0.7 | `Apache-2.0 / MIT` |
| `foldhash` | 0.1.5 | `Zlib` |
| `foldhash` | 0.2.0 | `Zlib` |
| `foreign-types` | 0.5.0 | `MIT/Apache-2.0` |
| `foreign-types-macros` | 0.2.4 | `MIT/Apache-2.0` |
| `foreign-types-shared` | 0.3.1 | `MIT/Apache-2.0` |
| `form_urlencoded` | 1.2.3 | `MIT OR Apache-2.0` |
| `futures` | 0.3.34 | `MIT OR Apache-2.0` |
| `futures-channel` | 0.3.34 | `MIT OR Apache-2.0` |
| `futures-core` | 0.3.34 | `MIT OR Apache-2.0` |
| `futures-executor` | 0.3.34 | `MIT OR Apache-2.0` |
| `futures-io` | 0.3.34 | `MIT OR Apache-2.0` |
| `futures-lite` | 2.7.0 | `Apache-2.0 OR MIT` |
| `futures-macro` | 0.3.34 | `MIT OR Apache-2.0` |
| `futures-sink` | 0.3.34 | `MIT OR Apache-2.0` |
| `futures-task` | 0.3.34 | `MIT OR Apache-2.0` |
| `futures-util` | 0.3.34 | `MIT OR Apache-2.0` |
| `gdk` | 0.19.0 | `MIT` |
| `gdk-pixbuf` | 0.22.11 | `MIT` |
| `gdk-pixbuf-sys` | 0.22.9 | `MIT` |
| `gdk-sys` | 0.19.0 | `MIT` |
| `gdkwayland-sys` | 0.19.0 | `MIT` |
| `gdkx11` | 0.19.0 | `MIT` |
| `gdkx11-sys` | 0.19.0 | `MIT` |
| `generic-array` | 0.14.7 | `MIT` |
| `gethostname` | 1.1.0 | `Apache-2.0` |
| `getopts` | 0.2.24 | `MIT OR Apache-2.0` |
| `getrandom` | 0.2.17 | `MIT OR Apache-2.0` |
| `getrandom` | 0.3.4 | `MIT OR Apache-2.0` |
| `getrandom` | 0.4.4 | `MIT OR Apache-2.0` |
| `gio` | 0.22.11 | `MIT` |
| `gio-sys` | 0.22.11 | `MIT` |
| `glib` | 0.22.11 | `MIT` |
| `glib-macros` | 0.22.11 | `MIT` |
| `glib-sys` | 0.22.11 | `MIT` |
| `glob` | 0.3.4 | `MIT OR Apache-2.0` |
| `gloo-net` | 0.6.0 | `MIT OR Apache-2.0` |
| `gloo-utils` | 0.2.0 | `MIT OR Apache-2.0` |
| `gobject-sys` | 0.22.9 | `MIT` |
| `gtk` | 0.19.0 | `MIT` |
| `gtk-sys` | 0.19.0 | `MIT` |
| `gtk3-macros` | 0.19.0 | `MIT` |
| `guardian` | 1.3.0 | `MIT OR Apache-2.0` |
| `half` | 2.7.1 | `MIT OR Apache-2.0` |
| `hashbrown` | 0.12.3 | `MIT OR Apache-2.0` |
| `hashbrown` | 0.15.5 | `MIT OR Apache-2.0` |
| `hashbrown` | 0.17.2 | `MIT OR Apache-2.0` |
| `hashlink` | 0.12.3 | `MIT OR Apache-2.0` |
| `heck` | 0.5.0 | `MIT OR Apache-2.0` |
| `hermit-abi` | 0.5.3 | `MIT OR Apache-2.0` |
| `hex` | 0.4.3 | `MIT OR Apache-2.0` |
| `hkdf` | 0.13.0 | `MIT OR Apache-2.0` |
| `hmac` | 0.13.0 | `MIT OR Apache-2.0` |
| `html-escape` | 0.2.15 | `MIT` |
| `html5ever` | 0.40.1 | `MIT OR Apache-2.0` |
| `http` | 1.6.0 | `MIT OR Apache-2.0` |
| `http-body` | 1.1.0 | `MIT` |
| `http-body-util` | 0.1.5 | `MIT` |
| `httparse` | 1.10.1 | `MIT OR Apache-2.0` |
| `httpdate` | 1.0.3 | `MIT OR Apache-2.0` |
| `hybrid-array` | 0.4.16 | `MIT OR Apache-2.0` |
| `hydration_context` | 0.3.2 | `MIT` |
| `hyper` | 1.13.1 | `MIT` |
| `hyper-rustls` | 0.27.10 | `Apache-2.0 OR ISC OR MIT` |
| `hyper-util` | 0.1.22 | `MIT` |
| `iana-time-zone` | 0.1.65 | `MIT OR Apache-2.0` |
| `iana-time-zone-haiku` | 0.1.2 | `MIT OR Apache-2.0` |
| `ico` | 0.6.0 | `MIT` |
| `icu_collections` | 2.4.0 | `Unicode-3.0` |
| `icu_locale_core` | 2.4.0 | `Unicode-3.0` |
| `icu_normalizer` | 2.4.0 | `Unicode-3.0` |
| `icu_normalizer_data` | 2.4.0 | `Unicode-3.0` |
| `icu_properties` | 2.4.0 | `Unicode-3.0` |
| `icu_properties_data` | 2.4.0 | `Unicode-3.0` |
| `icu_provider` | 2.4.0 | `Unicode-3.0` |
| `ident_case` | 1.0.1 | `MIT/Apache-2.0` |
| `idna` | 1.1.0 | `MIT OR Apache-2.0` |
| `idna_adapter` | 1.2.2 | `Apache-2.0 OR MIT` |
| `image` | 0.25.10 | `MIT OR Apache-2.0` |
| `indexmap` | 1.9.3 | `Apache-2.0 OR MIT` |
| `indexmap` | 2.15.0 | `Apache-2.0 OR MIT` |
| `infer` | 0.22.0 | `MIT` |
| `inout` | 0.2.6 | `MIT OR Apache-2.0` |
| `interpolator` | 0.5.0 | `MIT OR Apache-2.0` |
| `ipnet` | 2.12.3 | `MIT OR Apache-2.0` |
| `is-docker` | 0.2.0 | `MIT` |
| `is-wsl` | 0.4.0 | `MIT` |
| `itertools` | 0.14.0 | `MIT OR Apache-2.0` |
| `itoa` | 1.0.19 | `MIT OR Apache-2.0` |
| `javascriptcore-rs` | 2.1.0 | `MIT` |
| `javascriptcore-rs-sys` | 2.1.0 | `MIT` |
| `jni` | 0.21.1 | `MIT/Apache-2.0` |
| `jni` | 0.22.4 | `MIT OR Apache-2.0` |
| `jni-macros` | 0.22.4 | `MIT OR Apache-2.0` |
| `jni-sys` | 0.3.1 | `MIT OR Apache-2.0` |
| `jni-sys` | 0.4.1 | `MIT OR Apache-2.0` |
| `jni-sys-macros` | 0.4.1 | `MIT OR Apache-2.0` |
| `jobserver` | 0.1.35 | `MIT OR Apache-2.0` |
| `js-sys` | 0.3.107 | `MIT OR Apache-2.0` |
| `json-patch` | 5.0.0 | `MIT/Apache-2.0` |
| `jsonptr` | 0.8.2 | `MIT OR Apache-2.0` |
| `keyboard-types` | 0.8.3 | `MIT OR Apache-2.0` |
| `keyring` | 4.2.0 | `MIT OR Apache-2.0` |
| `keyring-core` | 1.1.0 | `MIT OR Apache-2.0` |
| `konst` | 0.2.20 | `Zlib` |
| `konst_macro_rules` | 0.2.19 | `Zlib` |
| `leptos` | 0.8.23 | `MIT` |
| `leptos_config` | 0.8.10 | `MIT` |
| `leptos_dom` | 0.8.8 | `MIT` |
| `leptos_hot_reload` | 0.8.7 | `MIT` |
| `leptos_macro` | 0.8.20 | `MIT` |
| `leptos_server` | 0.8.8 | `MIT` |
| `libappindicator` | 0.10.0 | `Apache-2.0 OR MIT` |
| `libappindicator-sys` | 0.10.0 | `Apache-2.0 OR MIT` |
| `libbz2-rs-sys` | 0.2.7 | `bzip2-1.0.6` |
| `libc` | 0.2.191 | `MIT OR Apache-2.0` |
| `libdbus-sys` | 0.2.7 | `Apache-2.0/MIT` |
| `libloading` | 0.9.1 | `ISC` |
| `libredox` | 0.1.25 | `MIT` |
| `libsqlite3-sys` | 0.41.0 | `MIT` |
| `link-section` | 0.19.4 | `Apache-2.0 OR MIT` |
| `linux-raw-sys` | 0.12.1 | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `litemap` | 0.8.3 | `Unicode-3.0` |
| `lock_api` | 0.4.14 | `MIT OR Apache-2.0` |
| `log` | 0.4.35 | `MIT OR Apache-2.0` |
| `lru-slab` | 0.1.3 | `MIT OR Apache-2.0 OR Zlib` |
| `lzma-rust2` | 0.25.0 | `Apache-2.0` |
| `lzma-rust2` | 0.26.1 | `Apache-2.0` |
| `lzma-sys` | 0.1.20 | `MIT/Apache-2.0` |
| `mac-notification-sys` | 0.6.16 | `MIT/Apache-2.0` |
| `manyhow` | 0.14.1 | `MIT OR Apache-2.0` |
| `manyhow-macros` | 0.14.1 | `MIT OR Apache-2.0` |
| `markup5ever` | 0.40.0 | `MIT OR Apache-2.0` |
| `md-5` | 0.11.0 | `MIT OR Apache-2.0` |
| `memchr` | 2.8.4 | `Unlicense OR MIT` |
| `memoffset` | 0.9.1 | `MIT` |
| `mime` | 0.3.18 | `MIT OR Apache-2.0` |
| `miniz_oxide` | 0.8.9 | `MIT OR Zlib OR Apache-2.0` |
| `miniz_oxide` | 0.9.1 | `MIT OR Zlib OR Apache-2.0` |
| `mio` | 1.2.6 | `MIT` |
| `moxcms` | 0.8.2 | `BSD-3-Clause OR Apache-2.0` |
| `muda` | 0.22.2 | `Apache-2.0 OR MIT` |
| `ndk` | 0.9.0 | `MIT OR Apache-2.0` |
| `ndk-context` | 0.1.1 | `MIT OR Apache-2.0` |
| `ndk-sys` | 0.6.0+11769913 | `MIT OR Apache-2.0` |
| `new_debug_unreachable` | 1.0.6 | `MIT` |
| `next_tuple` | 0.1.0 | `MIT` |
| `nix` | 0.32.0 | `MIT` |
| `nom` | 8.0.0 | `MIT` |
| `notify-rust` | 4.19.0 | `MIT OR Apache-2.0` |
| `num` | 0.4.3 | `MIT OR Apache-2.0` |
| `num-bigint` | 0.4.8 | `MIT OR Apache-2.0` |
| `num-complex` | 0.4.6 | `MIT OR Apache-2.0` |
| `num-conv` | 0.2.2 | `MIT OR Apache-2.0` |
| `num-integer` | 0.1.47 | `MIT OR Apache-2.0` |
| `num-iter` | 0.1.46 | `MIT OR Apache-2.0` |
| `num-rational` | 0.4.2 | `MIT OR Apache-2.0` |
| `num-traits` | 0.2.19 | `MIT OR Apache-2.0` |
| `num_enum` | 0.7.6 | `BSD-3-Clause OR MIT OR Apache-2.0` |
| `num_enum_derive` | 0.7.6 | `BSD-3-Clause OR MIT OR Apache-2.0` |
| `objc2` | 0.6.5 | `MIT` |
| `objc2-app-kit` | 0.3.2 | `Zlib OR Apache-2.0 OR MIT` |
| `objc2-cloud-kit` | 0.3.2 | `Zlib OR Apache-2.0 OR MIT` |
| `objc2-core-data` | 0.3.2 | `Zlib OR Apache-2.0 OR MIT` |
| `objc2-core-foundation` | 0.3.2 | `Zlib OR Apache-2.0 OR MIT` |
| `objc2-core-graphics` | 0.3.2 | `Zlib OR Apache-2.0 OR MIT` |
| `objc2-core-image` | 0.3.2 | `Zlib OR Apache-2.0 OR MIT` |
| `objc2-core-location` | 0.3.2 | `Zlib OR Apache-2.0 OR MIT` |
| `objc2-core-text` | 0.3.2 | `Zlib OR Apache-2.0 OR MIT` |
| `objc2-encode` | 4.1.0 | `MIT` |
| `objc2-exception-helper` | 0.1.1 | `Zlib OR Apache-2.0 OR MIT` |
| `objc2-foundation` | 0.3.2 | `MIT` |
| `objc2-io-surface` | 0.3.2 | `Zlib OR Apache-2.0 OR MIT` |
| `objc2-quartz-core` | 0.3.2 | `Zlib OR Apache-2.0 OR MIT` |
| `objc2-ui-kit` | 0.3.2 | `Zlib OR Apache-2.0 OR MIT` |
| `objc2-uniform-type-identifiers` | 0.3.2 | `Zlib OR Apache-2.0 OR MIT` |
| `objc2-user-notifications` | 0.3.2 | `Zlib OR Apache-2.0 OR MIT` |
| `objc2-web-kit` | 0.3.2 | `Zlib OR Apache-2.0 OR MIT` |
| `oco_ref` | 0.2.1 | `MIT` |
| `once_cell` | 1.21.4 | `MIT OR Apache-2.0` |
| `open` | 5.4.5 | `MIT` |
| `openssl-probe` | 0.2.2 | `MIT OR Apache-2.0` |
| `option-ext` | 0.2.0 | `MPL-2.0` |
| `or_poisoned` | 0.1.0 | `MIT` |
| `ordered-stream` | 0.2.0 | `MIT OR Apache-2.0` |
| `os_pipe` | 1.2.4 | `MIT` |
| `pango` | 0.22.9 | `MIT` |
| `pango-sys` | 0.22.11 | `MIT` |
| `parking` | 2.2.1 | `Apache-2.0 OR MIT` |
| `parking_lot` | 0.12.5 | `MIT OR Apache-2.0` |
| `parking_lot_core` | 0.9.12 | `MIT OR Apache-2.0` |
| `paste` | 1.0.15 | `MIT OR Apache-2.0` |
| `pathdiff` | 0.2.3 | `MIT/Apache-2.0` |
| `pbkdf2` | 0.13.0 | `MIT OR Apache-2.0` |
| `percent-encoding` | 2.3.2 | `MIT OR Apache-2.0` |
| `petgraph` | 0.8.3 | `MIT OR Apache-2.0` |
| `phf` | 0.14.0 | `MIT` |
| `phf_codegen` | 0.14.0 | `MIT` |
| `phf_generator` | 0.14.0 | `MIT` |
| `phf_macros` | 0.14.0 | `MIT` |
| `phf_shared` | 0.14.0 | `MIT` |
| `pin-project` | 1.2.0 | `Apache-2.0 OR MIT` |
| `pin-project-internal` | 1.2.0 | `Apache-2.0 OR MIT` |
| `pin-project-lite` | 0.2.19 | `Apache-2.0 OR MIT` |
| `piper` | 0.2.5 | `MIT OR Apache-2.0` |
| `pkg-config` | 0.3.34 | `MIT OR Apache-2.0` |
| `plist` | 1.10.5 | `MIT` |
| `png` | 0.18.1 | `MIT OR Apache-2.0` |
| `polling` | 3.12.0 | `Apache-2.0 OR MIT` |
| `potential_utf` | 0.1.6 | `Unicode-3.0` |
| `powerfmt` | 0.2.1 | `MIT OR Apache-2.0` |
| `ppmd-rust` | 1.6.0 | `CC0-1.0 OR MIT-0` |
| `precomputed-hash` | 0.1.1 | `MIT` |
| `prettyplease` | 0.3.0 | `MIT OR Apache-2.0` |
| `proc-macro-crate` | 3.5.0 | `MIT OR Apache-2.0` |
| `proc-macro-utils` | 0.10.0 | `MIT OR Apache-2.0` |
| `proc-macro2` | 1.0.107 | `MIT OR Apache-2.0` |
| `proc-macro2-diagnostics` | 0.11.0 | `MIT/Apache-2.0` |
| `process-wrap` | 11.1.0 | `Apache-2.0 OR MIT` |
| `pxfm` | 0.2.2 | `BSD-3-Clause OR Apache-2.0` |
| `quick-error` | 2.0.1 | `MIT/Apache-2.0` |
| `quick-xml` | 0.41.0 | `MIT` |
| `quick-xml` | 0.42.0 | `MIT` |
| `quinn` | 0.11.12 | `MIT OR Apache-2.0` |
| `quinn-proto` | 0.11.19 | `MIT OR Apache-2.0` |
| `quinn-udp` | 0.5.16 | `MIT OR Apache-2.0` |
| `quote` | 1.0.47 | `MIT OR Apache-2.0` |
| `quote-use` | 0.9.0 | `MIT` |
| `quote-use-macros` | 0.9.0 | `MIT` |
| `r-efi` | 5.3.0 | `MIT OR Apache-2.0 OR LGPL-2.1-or-later` |
| `r-efi` | 7.2.0 | `MIT OR Apache-2.0 OR LGPL-2.1-or-later` |
| `rand` | 0.10.5 | `MIT OR Apache-2.0` |
| `rand_core` | 0.10.1 | `MIT OR Apache-2.0` |
| `rand_pcg` | 0.10.3 | `MIT OR Apache-2.0` |
| `raw-window-handle` | 0.6.2 | `MIT OR Apache-2.0 OR Zlib` |
| `reactive_graph` | 0.2.16 | `MIT` |
| `reactive_stores` | 0.4.4 | `MIT` |
| `reactive_stores_macro` | 0.4.4 | `MIT` |
| `redox_syscall` | 0.5.18 | `MIT` |
| `redox_users` | 0.5.3 | `MIT` |
| `regex` | 1.13.2 | `MIT OR Apache-2.0` |
| `regex-automata` | 0.4.19 | `MIT OR Apache-2.0` |
| `regex-syntax` | 0.8.12 | `MIT OR Apache-2.0` |
| `reqwest` | 0.13.5 | `MIT OR Apache-2.0` |
| `rfd` | 0.18.0 | `MIT` |
| `ring` | 0.17.14 | `Apache-2.0 AND ISC` |
| `rsqlite-vfs` | 0.2.0 | `MIT` |
| `rstml` | 0.13.1 | `MIT` |
| `rusqlite` | 0.44.0 | `MIT` |
| `rustc-hash` | 2.1.4 | `Apache-2.0 OR MIT` |
| `rustc_version` | 0.4.1 | `MIT OR Apache-2.0` |
| `rustix` | 1.1.6 | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `rustls` | 0.23.49 | `Apache-2.0 OR ISC OR MIT` |
| `rustls-native-certs` | 0.8.5 | `Apache-2.0 OR ISC OR MIT` |
| `rustls-pki-types` | 1.16.0 | `MIT OR Apache-2.0` |
| `rustls-platform-verifier` | 0.7.1 | `MIT OR Apache-2.0` |
| `rustls-platform-verifier-android` | 0.2.0 | `MIT OR Apache-2.0` |
| `rustls-webpki` | 0.103.17 | `ISC` |
| `rustversion` | 1.0.23 | `MIT OR Apache-2.0` |
| `same-file` | 1.0.6 | `Unlicense/MIT` |
| `schannel` | 0.1.31 | `MIT` |
| `schemars` | 0.8.22 | `MIT` |
| `schemars_derive` | 0.8.22 | `MIT` |
| `scopeguard` | 1.2.0 | `MIT OR Apache-2.0` |
| `scraper` | 0.29.0 | `ISC` |
| `secret-service` | 5.2.0 | `MIT OR Apache-2.0` |
| `security-framework` | 3.7.0 | `MIT OR Apache-2.0` |
| `security-framework-sys` | 2.17.0 | `MIT OR Apache-2.0` |
| `selectors` | 0.41.0 | `MPL-2.0` |
| `semver` | 1.0.28 | `MIT OR Apache-2.0` |
| `send_wrapper` | 0.6.0 | `MIT/Apache-2.0` |
| `serde` | 1.0.230 | `MIT OR Apache-2.0` |
| `serde-untagged` | 0.1.9 | `MIT OR Apache-2.0` |
| `serde_core` | 1.0.230 | `MIT OR Apache-2.0` |
| `serde_derive` | 1.0.230 | `MIT OR Apache-2.0` |
| `serde_derive_internals` | 0.29.1 | `MIT OR Apache-2.0` |
| `serde_json` | 1.0.157 | `MIT OR Apache-2.0` |
| `serde_qs` | 0.15.0 | `MIT/Apache-2.0` |
| `serde_repr` | 0.1.21 | `MIT OR Apache-2.0` |
| `serde_spanned` | 1.1.3 | `MIT OR Apache-2.0` |
| `serde_with` | 3.25.0 | `MIT OR Apache-2.0` |
| `serde_with_macros` | 3.25.0 | `MIT OR Apache-2.0` |
| `serialize-to-javascript` | 0.1.2 | `MIT OR Apache-2.0` |
| `serialize-to-javascript-impl` | 0.1.2 | `MIT OR Apache-2.0` |
| `server_fn` | 0.8.13 | `MIT` |
| `server_fn_macro` | 0.8.12 | `MIT` |
| `server_fn_macro_default` | 0.8.6 | `MIT` |
| `servo_arc` | 0.5.0 | `MIT OR Apache-2.0` |
| `sevenz-rust2` | 0.28.0 | `Apache-2.0` |
| `sha1` | 0.11.0 | `MIT OR Apache-2.0` |
| `sha2` | 0.10.9 | `MIT OR Apache-2.0` |
| `sha2` | 0.11.3 | `MIT OR Apache-2.0` |
| `shlex` | 2.0.1 | `MIT OR Apache-2.0` |
| `signal-hook-registry` | 1.4.9 | `MIT OR Apache-2.0` |
| `simd-adler32` | 0.3.10 | `MIT` |
| `simd_cesu8` | 1.2.1 | `Apache-2.0 OR MIT` |
| `simdutf8` | 0.1.5 | `MIT OR Apache-2.0` |
| `siphasher` | 1.0.5 | `MIT OR Apache-2.0` |
| `slab` | 0.4.12 | `MIT` |
| `slotmap` | 1.1.1 | `Zlib` |
| `smallvec` | 1.16.6 | `MIT OR Apache-2.0` |
| `socket2` | 0.6.7 | `MIT OR Apache-2.0` |
| `soup3` | 0.9.0 | `MIT` |
| `soup3-sys` | 0.9.0 | `MIT` |
| `sqlite-wasm-rs` | 0.7.0 | `MIT` |
| `stable_deref_trait` | 1.2.1 | `MIT OR Apache-2.0` |
| `static_vcruntime` | 3.0.0 | `MIT OR Apache-2.0 OR Zlib` |
| `string_cache` | 0.11.0 | `MIT OR Apache-2.0` |
| `string_cache_codegen` | 0.11.2 | `MIT OR Apache-2.0` |
| `strsim` | 0.11.1 | `MIT` |
| `subtle` | 2.6.1 | `BSD-3-Clause` |
| `swift-rs` | 1.0.9 | `MIT OR Apache-2.0` |
| `syn` | 2.0.119 | `MIT OR Apache-2.0` |
| `syn` | 3.0.10 | `MIT OR Apache-2.0` |
| `sync_wrapper` | 1.0.3 | `Apache-2.0` |
| `synstructure` | 0.14.0 | `MIT` |
| `system-deps` | 7.0.8 | `MIT OR Apache-2.0` |
| `system-deps` | 9.0.1 | `MIT OR Apache-2.0` |
| `tachys` | 0.2.19 | `MIT` |
| `tao` | 0.38.0 | `Apache-2.0` |
| `tao-macros` | 0.1.4 | `MIT OR Apache-2.0` |
| `tar` | 0.4.46 | `MIT OR Apache-2.0` |
| `target-lexicon` | 0.13.5 | `Apache-2.0 WITH LLVM-exception` |
| `tauri` | 2.13.1 | `Apache-2.0 OR MIT` |
| `tauri-build` | 2.8.1 | `Apache-2.0 OR MIT` |
| `tauri-codegen` | 2.8.1 | `Apache-2.0 OR MIT` |
| `tauri-macros` | 2.8.1 | `Apache-2.0 OR MIT` |
| `tauri-plugin` | 2.8.1 | `Apache-2.0 OR MIT` |
| `tauri-plugin-clipboard-manager` | 2.5.0 | `Apache-2.0 OR MIT` |
| `tauri-plugin-dialog` | 2.9.0 | `Apache-2.0 OR MIT` |
| `tauri-plugin-fs` | 2.8.0 | `Apache-2.0 OR MIT` |
| `tauri-plugin-notification` | 2.8.1 | `Apache-2.0 OR MIT` |
| `tauri-plugin-opener` | 2.7.3 | `Apache-2.0 OR MIT` |
| `tauri-plugin-single-instance` | 2.5.5 | `Apache-2.0 OR MIT` |
| `tauri-runtime` | 2.13.1 | `Apache-2.0 OR MIT` |
| `tauri-runtime-wry` | 2.14.0 | `Apache-2.0 OR MIT` |
| `tauri-utils` | 2.11.1 | `Apache-2.0 OR MIT` |
| `tauri-winres` | 0.3.7 | `MIT` |
| `tauri-winrt-notification` | 0.8.1 | `MIT OR Apache-2.0` |
| `tempfile` | 3.27.0 | `MIT OR Apache-2.0` |
| `tendril` | 0.5.1 | `MIT OR Apache-2.0` |
| `thiserror` | 1.0.69 | `MIT OR Apache-2.0` |
| `thiserror` | 2.0.21 | `MIT OR Apache-2.0` |
| `thiserror-impl` | 1.0.69 | `MIT OR Apache-2.0` |
| `thiserror-impl` | 2.0.21 | `MIT OR Apache-2.0` |
| `throw_error` | 0.3.1 | `MIT` |
| `tiff` | 0.11.3 | `MIT` |
| `time` | 0.3.55 | `MIT OR Apache-2.0` |
| `time-core` | 0.1.9 | `MIT OR Apache-2.0` |
| `time-macros` | 0.2.32 | `MIT OR Apache-2.0` |
| `tinystr` | 0.8.5 | `Unicode-3.0` |
| `tinyvec` | 1.13.3 | `Zlib OR Apache-2.0 OR MIT` |
| `tokio` | 1.54.2 | `MIT` |
| `tokio-macros` | 2.7.2 | `MIT` |
| `tokio-rustls` | 0.26.6 | `MIT OR Apache-2.0` |
| `tokio-util` | 0.7.20 | `MIT` |
| `toml` | 1.2.3+spec-1.1.0 | `MIT OR Apache-2.0` |
| `toml_datetime` | 1.1.3+spec-1.1.0 | `MIT OR Apache-2.0` |
| `toml_edit` | 0.25.21+spec-1.1.0 | `MIT OR Apache-2.0` |
| `toml_parser` | 1.1.7+spec-1.1.0 | `MIT OR Apache-2.0` |
| `toml_writer` | 1.2.0+spec-1.1.0 | `MIT OR Apache-2.0` |
| `tower` | 0.5.3 | `MIT` |
| `tower-http` | 0.6.11 | `MIT` |
| `tower-layer` | 0.3.3 | `MIT` |
| `tower-service` | 0.3.3 | `MIT` |
| `tracing` | 0.1.44 | `MIT` |
| `tracing-attributes` | 0.1.32 | `MIT` |
| `tracing-core` | 0.1.37 | `MIT` |
| `tray-icon` | 0.27.0 | `MIT OR Apache-2.0` |
| `tree_magic_mini` | 3.2.2 | `MIT` |
| `try-lock` | 0.2.5 | `MIT` |
| `typed-builder` | 0.23.2 | `MIT OR Apache-2.0` |
| `typed-builder-macro` | 0.23.2 | `MIT OR Apache-2.0` |
| `typed-path` | 0.13.0 | `MIT OR Apache-2.0` |
| `typeid` | 1.0.3 | `MIT OR Apache-2.0` |
| `typenum` | 1.20.1 | `MIT OR Apache-2.0` |
| `uds_windows` | 1.2.1 | `MIT` |
| `unicode-ident` | 1.0.27 | `(MIT OR Apache-2.0) AND Unicode-3.0` |
| `unicode-segmentation` | 1.14.0 | `MIT OR Apache-2.0` |
| `unicode-width` | 0.2.3 | `MIT OR Apache-2.0` |
| `unicode-xid` | 0.2.6 | `MIT OR Apache-2.0` |
| `unrar` | 0.5.8 | `MIT OR Apache-2.0` |
| `unrar_sys` | 0.5.8 | `MIT OR Apache-2.0` |
| `untrusted` | 0.9.0 | `ISC` |
| `url` | 2.5.9 | `MIT OR Apache-2.0` |
| `urlpattern` | 0.6.0 | `MIT` |
| `utf8_iter` | 1.1.0 | `Apache-2.0 OR MIT` |
| `utf_types` | 1.0.0 | `Apache-2.0 OR MIT` |
| `uuid` | 1.29.3 | `Apache-2.0 OR MIT` |
| `vcpkg` | 0.2.15 | `MIT/Apache-2.0` |
| `version-compare` | 0.2.1 | `MIT` |
| `version_check` | 0.9.5 | `MIT/Apache-2.0` |
| `vswhom` | 0.1.0 | `MIT` |
| `vswhom-sys` | 0.1.3 | `MIT` |
| `walkdir` | 2.5.1 | `Unlicense/MIT` |
| `want` | 0.3.2 | `MIT` |
| `wasi` | 0.11.1+wasi-snapshot-preview1 | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `wasip2` | 1.0.4+wasi-0.2.12 | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `wasm-bindgen` | 0.2.130 | `MIT OR Apache-2.0` |
| `wasm-bindgen-futures` | 0.4.80 | `MIT OR Apache-2.0` |
| `wasm-bindgen-macro` | 0.2.130 | `MIT OR Apache-2.0` |
| `wasm-bindgen-macro-support` | 0.2.130 | `MIT OR Apache-2.0` |
| `wasm-bindgen-shared` | 0.2.130 | `MIT OR Apache-2.0` |
| `wasm-streams` | 0.5.0 | `MIT OR Apache-2.0` |
| `wasm_split_helpers` | 0.2.3 | `MIT OR Apache-2.0` |
| `wasm_split_macros` | 0.2.2 | `MIT OR Apache-2.0` |
| `wayland-backend` | 0.3.17 | `MIT` |
| `wayland-client` | 0.31.15 | `MIT` |
| `wayland-protocols` | 0.32.13 | `MIT` |
| `wayland-protocols-wlr` | 0.3.12 | `MIT` |
| `wayland-scanner` | 0.31.11 | `MIT` |
| `wayland-sys` | 0.31.11 | `MIT` |
| `web-sys` | 0.3.107 | `MIT OR Apache-2.0` |
| `web-time` | 1.1.0 | `MIT OR Apache-2.0` |
| `web_atoms` | 0.3.0 | `MIT OR Apache-2.0` |
| `webkit2gtk` | 3.1.0 | `MIT` |
| `webkit2gtk-sys` | 3.1.0 | `MIT` |
| `webpki-root-certs` | 1.0.12 | `CDLA-Permissive-2.0` |
| `webview2-com` | 0.39.1 | `MIT` |
| `webview2-com-macros` | 0.8.1 | `MIT` |
| `webview2-com-sys` | 0.39.1 | `MIT` |
| `weezl` | 0.1.12 | `MIT OR Apache-2.0` |
| `widestring` | 1.2.1 | `MIT OR Apache-2.0` |
| `winapi` | 0.3.9 | `MIT/Apache-2.0` |
| `winapi-i686-pc-windows-gnu` | 0.4.0 | `MIT/Apache-2.0` |
| `winapi-util` | 0.1.11 | `Unlicense OR MIT` |
| `winapi-x86_64-pc-windows-gnu` | 0.4.0 | `MIT/Apache-2.0` |
| `window-vibrancy` | 0.8.1 | `Apache-2.0 OR MIT` |
| `windows` | 0.101.0 | `MIT OR Apache-2.0` |
| `windows` | 0.62.2 | `MIT OR Apache-2.0` |
| `windows-collections` | 0.101.0 | `MIT OR Apache-2.0` |
| `windows-collections` | 0.3.2 | `MIT OR Apache-2.0` |
| `windows-core` | 0.101.0 | `MIT OR Apache-2.0` |
| `windows-core` | 0.62.2 | `MIT OR Apache-2.0` |
| `windows-future` | 0.101.0 | `MIT OR Apache-2.0` |
| `windows-future` | 0.3.2 | `MIT OR Apache-2.0` |
| `windows-implement` | 0.101.0 | `MIT OR Apache-2.0` |
| `windows-implement` | 0.60.2 | `MIT OR Apache-2.0` |
| `windows-interface` | 0.101.0 | `MIT OR Apache-2.0` |
| `windows-interface` | 0.59.3 | `MIT OR Apache-2.0` |
| `windows-link` | 0.101.0 | `MIT OR Apache-2.0` |
| `windows-link` | 0.2.1 | `MIT OR Apache-2.0` |
| `windows-native-keyring-store` | 1.1.0 | `MIT OR Apache-2.0` |
| `windows-numerics` | 0.101.0 | `MIT OR Apache-2.0` |
| `windows-numerics` | 0.3.1 | `MIT OR Apache-2.0` |
| `windows-reference` | 0.101.0 | `MIT OR Apache-2.0` |
| `windows-result` | 0.101.0 | `MIT OR Apache-2.0` |
| `windows-result` | 0.4.1 | `MIT OR Apache-2.0` |
| `windows-strings` | 0.101.0 | `MIT OR Apache-2.0` |
| `windows-strings` | 0.5.1 | `MIT OR Apache-2.0` |
| `windows-sys` | 0.101.0 | `MIT OR Apache-2.0` |
| `windows-sys` | 0.45.0 | `MIT OR Apache-2.0` |
| `windows-sys` | 0.52.0 | `MIT OR Apache-2.0` |
| `windows-sys` | 0.61.2 | `MIT OR Apache-2.0` |
| `windows-targets` | 0.42.2 | `MIT OR Apache-2.0` |
| `windows-targets` | 0.52.6 | `MIT OR Apache-2.0` |
| `windows-threading` | 0.101.0 | `MIT OR Apache-2.0` |
| `windows-threading` | 0.2.1 | `MIT OR Apache-2.0` |
| `windows-time` | 0.101.0 | `MIT OR Apache-2.0` |
| `windows-version` | 0.1.7 | `MIT OR Apache-2.0` |
| `windows_aarch64_gnullvm` | 0.42.2 | `MIT OR Apache-2.0` |
| `windows_aarch64_gnullvm` | 0.52.6 | `MIT OR Apache-2.0` |
| `windows_aarch64_msvc` | 0.42.2 | `MIT OR Apache-2.0` |
| `windows_aarch64_msvc` | 0.52.6 | `MIT OR Apache-2.0` |
| `windows_i686_gnu` | 0.42.2 | `MIT OR Apache-2.0` |
| `windows_i686_gnu` | 0.52.6 | `MIT OR Apache-2.0` |
| `windows_i686_gnullvm` | 0.52.6 | `MIT OR Apache-2.0` |
| `windows_i686_msvc` | 0.42.2 | `MIT OR Apache-2.0` |
| `windows_i686_msvc` | 0.52.6 | `MIT OR Apache-2.0` |
| `windows_x86_64_gnu` | 0.42.2 | `MIT OR Apache-2.0` |
| `windows_x86_64_gnu` | 0.52.6 | `MIT OR Apache-2.0` |
| `windows_x86_64_gnullvm` | 0.42.2 | `MIT OR Apache-2.0` |
| `windows_x86_64_gnullvm` | 0.52.6 | `MIT OR Apache-2.0` |
| `windows_x86_64_msvc` | 0.42.2 | `MIT OR Apache-2.0` |
| `windows_x86_64_msvc` | 0.52.6 | `MIT OR Apache-2.0` |
| `winnow` | 1.0.5 | `MIT` |
| `winreg` | 0.56.0 | `MIT` |
| `wit-bindgen` | 0.57.1 | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `wl-clipboard-rs` | 0.9.5 | `MIT OR Apache-2.0` |
| `writeable` | 0.6.4 | `Unicode-3.0` |
| `wry` | 0.58.2 | `Apache-2.0 OR MIT` |
| `x11` | 2.21.0 | `MIT` |
| `x11-dl` | 2.21.0 | `MIT` |
| `x11rb` | 0.13.2 | `MIT OR Apache-2.0` |
| `x11rb-protocol` | 0.13.2 | `MIT OR Apache-2.0` |
| `xattr` | 1.7.0 | `MIT OR Apache-2.0` |
| `xxhash-rust` | 0.8.21 | `BSL-1.0` |
| `xz2` | 0.1.7 | `MIT/Apache-2.0` |
| `yoke` | 0.8.4 | `Unicode-3.0` |
| `yoke-derive` | 0.8.4 | `Unicode-3.0` |
| `zbus` | 5.19.0 | `MIT` |
| `zbus` | 6.6.0 | `MIT` |
| `zbus-secret-service-keyring-store` | 1.0.1 | `MIT OR Apache-2.0` |
| `zbus_macros` | 5.19.0 | `MIT` |
| `zbus_macros` | 6.6.0 | `MIT` |
| `zbus_names` | 4.3.5 | `MIT` |
| `zbus_utils` | 6.2.0 | `MIT` |
| `zcheapstr` | 1.4.0 | `MIT` |
| `zerocopy` | 0.8.66 | `BSD-2-Clause OR Apache-2.0 OR MIT` |
| `zerocopy-derive` | 0.8.66 | `BSD-2-Clause OR Apache-2.0 OR MIT` |
| `zerofrom` | 0.1.8 | `Unicode-3.0` |
| `zerofrom-derive` | 0.1.8 | `Unicode-3.0` |
| `zeroize` | 1.9.2 | `Apache-2.0 OR MIT` |
| `zeroize_derive` | 1.5.0 | `Apache-2.0 OR MIT` |
| `zerotrie` | 0.2.5 | `Unicode-3.0` |
| `zerovec` | 0.11.9 | `Unicode-3.0` |
| `zerovec-derive` | 0.11.7 | `Unicode-3.0` |
| `zip` | 9.9.0 | `MIT` |
| `zlib-rs` | 0.6.9 | `Zlib` |
| `zmij` | 1.0.23 | `MIT` |
| `zocket` | 0.2.1 | `MIT` |
| `zopfli` | 0.8.4 | `Apache-2.0` |
| `zruntime` | 0.2.5 | `MIT` |
| `zstd` | 0.14.5 | `BSD-3-Clause` |
| `zstd-safe` | 8.4.0 | `BSD-3-Clause` |
| `zstd-sys` | 2.2.0+zstd.1.6.0 | `BSD-3-Clause AND BSD-2-Clause` |
| `zune-core` | 0.5.4 | `MIT OR Apache-2.0 OR Zlib` |
| `zune-jpeg` | 0.5.15 | `MIT OR Apache-2.0 OR Zlib` |
| `zvariant` | 5.15.1 | `MIT` |
| `zvariant_derive` | 5.15.1 | `MIT` |
| `zvariant_utils` | 4.2.0 | `MIT` |

<!-- end of crate list -->
