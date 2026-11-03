"""Offline source-only schema check and independent framing vectors; no SQL/I/O ports."""
import hashlib
import json
import re
import struct
from pathlib import Path

SOURCE = Path('crates/edda-runtime/src/backup/tiered_plan/state_inventory.rs')
DDL = [Path('migrations') / name for name in [
    '0036_galaxy_state.sql', '0039_galaxy_tiered.sql',
    '0040_galaxy_import_recovery.sql', '0041_galaxy_legacy_conversion.sql']]
TYPES = dict(Bool='pg_catalog.bool', I16='pg_catalog.int2', I32='pg_catalog.int4',
             I64='pg_catalog.int8', F64='pg_catalog.float8', Text='pg_catalog.text',
             Bytes='pg_catalog.bytea', JsonbText='pg_catalog.jsonb',
             TimestampMicros='pg_catalog.timestamptz', Cube3Bounds='public.cube',
             World='edda_galaxy_v1.world', GameId='edda_galaxy_v1.game_id',
             Instant='edda_market.instant')
TAGS = {name: i + 1 for i, name in enumerate(TYPES)}
ALIASES = dict(boolean='Bool', smallint='I16', integer='I32', bigint='I64',
               text='Text', bytea='Bytes', jsonb='JsonbText', timestamptz='TimestampMicros',
               **{'double precision': 'F64', 'public.cube': 'Cube3Bounds',
                  'edda_galaxy_v1.world': 'World', 'edda_galaxy_v1.game_id': 'GameId',
                  'edda_market.instant': 'Instant'})


def split_sql(text):
    """Only named immutable DDL fixtures; not an operational SQL parser."""
    result, start, level, quote, i = [], 0, 0, False, 0
    while i < len(text):
        c = text[i]
        if c == "'":
            if quote and i + 1 < len(text) and text[i + 1] == "'":
                i += 2
                continue
            quote = not quote
        elif not quote:
            level += (c == '(') - (c == ')')
            if c == ',' and level == 0:
                result.append(text[start:i].strip())
                start = i + 1
        i += 1
    result.append(text[start:].strip())
    return result


def catalog():
    result = {}
    for path in DDL:
        text = re.sub(r'--[^\n]*', '', path.read_text())
        for match in re.finditer(r'CREATE\s+(UNLOGGED\s+)?TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?(edda_\w+\.\w+)\s*\(', text):
            start = match.end()
            level, quote, i = 1, False, start
            while level:
                c = text[i]
                if c == "'":
                    if quote and text[i + 1:i + 2] == "'":
                        i += 2
                        continue
                    quote = not quote
                elif not quote:
                    level += (c == '(') - (c == ')')
                i += 1
            body = text[start:i - 1]
            pk = re.search(r'PRIMARY\s+KEY\s*\(([^)]+)\)', body)
            keys = [s.strip() for s in pk[1].split(',')] if pk else []
            cols = []
            for part in split_sql(body):
                if part.startswith(('PRIMARY ', 'FOREIGN ', 'CHECK', 'UNIQUE')):
                    continue
                col = re.match(r'(\w+)\s+(double precision|[\w.]+)(.*)', part, re.S)
                assert col and col[2] in ALIASES, part
                if 'PRIMARY KEY' in col[3]:
                    keys.append(col[1])
                cols.append([col[1], ALIASES[col[2]], 'NOT NULL' not in col[3]])
            for col in cols:
                if col[0] in keys:
                    col[2] = False
            result[match[2]] = [not bool(match[1]), keys, cols]
        for alter in re.finditer(r'ALTER TABLE\s+(edda_\w+\.\w+)([^;]*);', text, re.S):
            for col in re.finditer(r'ADD COLUMN\s+(\w+)\s+([\w.]+)([^,;]*)', alter[2]):
                result[alter[1]][2].append([col[1], ALIASES[col[2]], 'NOT NULL' not in col[3]])
    return result


def registry():
    found = []
    for match in re.finditer(r'table!\("([^"]+)",(\w+),\[([^]]+)\],\[([^]]+)\]\)', SOURCE.read_text()):
        cols = [[c[1], c[2], c[3] == '?'] for c in re.finditer(r'(\w+):(\w+)([!?])', match[4])]
        found.append((match[1], match[2] == 'Durable', match[3].split(','), cols))
    assert len(found) == 28
    expected = catalog()
    assert len(expected) == 28 and set(expected) == {t[0] for t in found}
    for name, durable, keys, cols in found:
        assert [durable, keys, cols] == expected[name], name
    return found


def u32(n):
    return struct.pack('>I', n)


def u64(n):
    return struct.pack('>Q', n)


def sized(s):
    b = s.encode('utf8')
    return u32(len(b)) + b


def header(t):
    name, durable, keys, cols = t
    return (sized(name) + bytes([durable]) + u32(len(cols)) +
            b''.join(sized(n) + bytes([TAGS[k], nullable]) + sized(TYPES[k]) for n, k, nullable in cols) +
            u32(len(keys)) + b''.join(sized(k) for k in keys))


def payload(kind, value):
    if value is None:
        return b''
    if kind == 'Bool':
        return bytes([value])
    if kind in ['I16', 'I32', 'I64', 'TimestampMicros']:
        return struct.pack({'I16': '>h', 'I32': '>i', 'I64': '>q', 'TimestampMicros': '>q'}[kind], value)
    if kind == 'F64':
        return struct.pack('>d', value)
    if kind == 'Bytes':
        return value
    if kind == 'Cube3Bounds':
        return b'\x03' + b''.join(struct.pack('>d', n) for n in value)
    return value.encode('utf8')


def reference():
    tables = registry()
    codec = 'edda-tiered-state-frame-v1'
    seq, owner = 'edda_galaxy_v1.source_descriptor_id_seq', 'edda_galaxy_v1.source_descriptor.id'
    layout = hashlib.sha256(sized('edda-tiered-backup-registry-v1') + sized(codec) + u32(28) +
                            b''.join(header(t) for t in tables) + sized(seq) + sized(owner)).digest()
    by_name = {t[0]: t for t in tables}
    def digest(name, values):
        t = by_name[name]
        frames = []
        for row in values:
            assert len(row) == len(t[3])
            cells = [bytes([v is not None]) + u64(len(payload(c[1], v))) + payload(c[1], v) for c, v in zip(t[3], row)]
            frames.append(b'R' + u32(len(cells)) + b''.join(cells))
        data = b''.join(frames)
        h = hashlib.sha256(sized(codec) + layout + header(t) + data + b'F' + u64(len(values)) + u64(len(data)))
        return dict(table=name, rows=len(values), framed_bytes=len(data), sha256=h.hexdigest())
    row = ['live', '18446744073709551615', 'Δ synthetic', 0.0, 1.0, 2.0]
    negative_zero = row.copy()
    negative_zero[3] = -0.0
    return dict(registry_sha256=layout.hex(), schema_source_only=dict(tables=28, columns=sum(len(t[3]) for t in tables), ddl_sha256={str(p): hashlib.sha256(p.read_bytes()).hexdigest() for p in DDL}), vectors={
        'empty_migration': digest('edda_galaxy.migration', []),
        'one_system_index': digest('edda_galaxy_v1.system_index', [row]),
        'negative_zero_system_index': digest('edda_galaxy_v1.system_index', [negative_zero]),
        'one_metadata': digest('edda_galaxy_v1.system_metadata', [['live', '1', None, False, '1.2300', None, None, '{"source-json-v1": "1.234567890123456789e+20"}']]),
        'one_chunk': digest('edda_galaxy_v1.chunk', [['live', bytes(range(20)), 'synthetic-cell', 0, [-0.0, -1.0, -2.0, 1.0, 2.0, 3.0], 'unpacked', 1, None, 0]]),
        'one_evidence': digest('edda_galaxy.evidence', [['a' * 64, -1, 'synthetic', 0, 0]])})


if __name__ == '__main__':
    print(json.dumps(reference(), ensure_ascii=False, indent=2))
