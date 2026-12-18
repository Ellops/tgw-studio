# ESP32-C3, 4 MB flash

The files written in front of the app on a TGW node, byte for byte what
`espflash flash --chip esp32c3 --partition-table partitions.csv` writes:

| File | Flash offset | Bytes | SHA-256 |
|---|---|---:|---|
| `bootloader.bin` | `0x0` | 20,560 | `63e4ff4d93f02a90c038f0a5dd10af9322b414a29a8536c0eda67e824802c99e` |
| `partition-table.bin` | `0x8000` | 256 | `48cb8357894e12d3a9707952eafc71892508e204e163306a9af2559ede09f055` |

`partitions.csv` is a copy of `firmware/partitions.csv` from
[`telemetry-node-esp32`](https://github.com/Ellops/telemetry-node-esp32); a test checks that it
compiles to `partition-table.bin`.

## Where they come from

Both were cut from a merged image made with espflash 4.7.0:

```bash
espflash save-image --chip esp32c3 --merge --flash-size 4mb \
  --partition-table partitions.csv firmware merged.bin
```

- `bootloader.bin` is espflash's bundled ESP-IDF second-stage bootloader for the ESP32-C3, with
  its header set to DIO, 40 MHz, 4 MB (header byte 3 is `0x20`) and its SHA-256 updated; on the
  board it logs `SPI Speed : 40MHz` and `SPI Mode : DIO`. It is cut at its real end: header,
  segments, checksum padding and the 32-byte digest.
- `partition-table.bin` is the table's 7 entries and its MD5 entry. The flasher erases the rest of
  the sector, which leaves it `0xFF` as in the merged image.

Neither file depends on the app. The bootloader is ESP-IDF code (Apache-2.0), shipped by espflash
(MIT or Apache-2.0).
