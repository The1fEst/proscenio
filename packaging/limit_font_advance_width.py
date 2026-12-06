#!/usr/bin/env python3
import os
import struct
import sys

MAX_ADVANCE_WIDTH = 1200
HHEA_ADVANCE_WIDTH_MAX_OFFSET = 10
HEAD_CHECKSUM_ADJUSTMENT_OFFSET = 8
CHECKSUM_MAGIC = 0xB1B0AFBA


def compute_checksum(data):
    data = data + bytes(-len(data) % 4)
    return sum(struct.unpack(f">{len(data) // 4}I", data)) & 0xFFFFFFFF


def find_table(font, tag):
    table_count = struct.unpack_from(">H", font, 4)[0]
    for index in range(table_count):
        record = 12 + 16 * index
        if font[record : record + 4] == tag:
            offset, length = struct.unpack_from(">II", font, record + 8)
            return record, offset, length
    raise ValueError(f"no {tag.decode()} table")


def limit_advance_width(font):
    record, offset, length = find_table(font, b"hhea")
    field = offset + HHEA_ADVANCE_WIDTH_MAX_OFFSET
    if struct.unpack_from(">H", font, field)[0] <= MAX_ADVANCE_WIDTH:
        return False
    struct.pack_into(">H", font, field, MAX_ADVANCE_WIDTH)
    struct.pack_into(">I", font, record + 4, compute_checksum(font[offset : offset + length]))
    _, head_offset, _ = find_table(font, b"head")
    adjustment = head_offset + HEAD_CHECKSUM_ADJUSTMENT_OFFSET
    struct.pack_into(">I", font, adjustment, 0)
    struct.pack_into(">I", font, adjustment, (CHECKSUM_MAGIC - compute_checksum(font)) & 0xFFFFFFFF)
    return True


def main(paths):
    for path in paths:
        with open(path, "rb") as file:
            font = bytearray(file.read())
        if limit_advance_width(font):
            with open(path + ".tmp", "wb") as file:
                file.write(font)
            os.replace(path + ".tmp", path)


if __name__ == "__main__":
    main(sys.argv[1:])
