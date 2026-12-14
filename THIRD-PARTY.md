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
