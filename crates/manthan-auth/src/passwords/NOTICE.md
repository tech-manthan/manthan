# Bundled breached-password list

`xato-net-100k.txt` is used by `../breached.rs` for `auth.password.breached_check` (R4-4).

## Source

- File: `Passwords/Common-Credentials/xato-net-10-million-passwords-100000.txt` from SecLists,
  <https://github.com/danielmiessler/SecLists>, branch `master`, last changed in commit `c205c36a44`
  (2025-05-08). Downloaded 2026-12-23. SHA-256 of the downloaded file:
  `1472aafa2561df5e3293aee252aee3ca660c12b399a283cf808bb01b39be388b` (100,000 lines).
- The file holds the 100,000 most common passwords of the ten-million-password set that Mark Burnett
  (xato.net) released in February 2015, which he said he "released ... to the public domain"
  (<https://medium.com/xato-security/today-i-am-releasing-ten-million-passwords-b6278bbe7495>).
  The list holds passwords only, no user names.

## Changes made for Manthan

Each line was trimmed and lowercased (the checker lowercases before it looks), empty lines and one
spreadsheet artifact (`#NAME?`) were dropped, duplicates removed and the rest sorted by byte value so
that the checker can binary-search it. Result: 96,516 entries, 755,248 bytes, SHA-256
`0a2312d16a0b12444c8b26c5230c5fa8685d8bbb840c5d297a23c47d07f15532`.

## Licence

The underlying data was dedicated to the public domain by its author (above). The SecLists
compilation is distributed under the MIT licence, reproduced here as it requires:

```text
MIT License

Copyright (c) 2018 Daniel Miessler

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
