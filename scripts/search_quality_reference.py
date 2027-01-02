"""Independent reference for the fixed, authored #46 search-quality rehearsal."""
from contextlib import closing
import sqlite3
from typing import NamedTuple


class Doc(NamedTuple):
    source_key: str
    version: int
    priority: int
    verified_stamp: int
    title: str
    tags: str
    text: str
    path: str


CORPUS = (
    Doc('d01', 2, 1, 100, '배포 전 검사', '운영 품질', '배포 전 생성 파일 검사', 'guides/deploy-check.md'),
    Doc('d01', 2, 1, 100, '배포 전 검사', '운영 품질', '배포 전 생성 파일 검사', 'guides/deploy-check.md'),
    Doc('d02', 1, 0, 110, '배포할 때 알림', '알림', '배포할 때 화면 알림을 확인', 'guides/deploy-notify.md'),
    Doc('d03', 1, 0, 90, '생성파일 정리', '정리', '생성파일을 정리한다', 'guides/artifacts.md'),
    Doc('d04', 1, 0, 95, 'Git 작업 상태', 'git 명령', 'git status 로 작업 트리 상태를 확인', 'guides/git-status.md'),
    Doc('d05', 1, 0, 105, '배포 후 확인', '운영', '배포 후 로그 확인', 'guides/deploy-after.md'),
    Doc('d06', 1, 0, 87, '빌드 로그', '생성 파일', '빌드 결과와 생성 파일 목록', 'guides/build-log.md'),
    Doc('d07', 1, 0, 80, '패키지 상태', '의존성', 'git status 와 패키지 변경을 표시', 'guides/package-status.md'),
    Doc('d08', 1, 0, 120, '배포 일정', '일정', '배포 일정을 팀에 공유', 'guides/deploy-schedule.md'),
    Doc('d09', 1, 1, 80, '배포 롤백', '복구', '배포 실패 뒤 복원 절차', 'guides/rollback.md'),
    Doc('d10', 1, 0, 75, '인증 점검', '인증', '접근 권한과 인증 상태 확인', 'guides/auth.md'),
    Doc('d11', 1, 0, 65, '운영 문서', '배포', '운영 문서의 목차 확인', 'guides/ops.md'),
)
# Expected relevance is independently authored, prior to measurement.
QUERIES = (
    ('q1', '배포', 'd01@2'),
    ('q2', '배포할 때', 'd01@2'),
    ('q3', '생성파일', 'd01@2'),
    ('q4', '생성 파일', 'd01@2'),
    ('q5', 'git status', 'd04@1'),
)
PATHS = (
    ('p1', 'guides/deploy-check.md', 'd01@2'),
    ('p2', 'guides/Deploy-check.md', None),
)
LANES = (
    ('baseline', ('title', 'text')),
    ('tags', ('title', 'text', 'tags')),
    ('normalized', ('title', 'text', 'tags')),
)


def _key(doc):
    return f'{doc.source_key}@{doc.version}'


def _unique():
    entries = {}
    for doc in CORPUS:
        key = (doc.source_key, doc.version)
        if key in entries and entries[key] != doc:
            raise ValueError('conflicting authored duplicate')
        entries[key] = doc
    return [entries[key] for key in sorted(entries)]


def _aliases(text):
    words = text.split(' ')
    pairs = [a + b for a, b in zip(words, words[1:]) if a and b]
    return ' '.join([text, *pairs])


def _quoted(text):
    return '"' + text.replace('"', '""') + '"'


def _ranking(doc, field_count):
    return (-doc.priority, -field_count, -doc.verified_stamp, doc.source_key, doc.version)


def _lane_results(db, docs, lane, fields):
    # Table and column names come only from the fixed LANES definition.
    # Default tokenizer is intentionally identical across all three FTS5 lanes.
    table = 'quality_' + lane
    columns = ','.join(fields)
    db.execute(f'CREATE VIRTUAL TABLE {table} USING fts5({columns})')
    slots = ','.join('?' for _ in range(len(fields) + 1))
    transform = _aliases if lane == 'normalized' else lambda s: s
    db.executemany(
        f'INSERT INTO {table}(rowid,{columns}) VALUES ({slots})',
        ((rowid, *(transform(getattr(doc, field)) for field in fields))
         for rowid, doc in enumerate(docs, 1)),
    )
    for qid, query, expected in QUERIES:
        phrase = _quoted(query.replace(' ', '')) if lane == 'normalized' else query
        matches = {}
        # Count each matching field once, independent of FTS scores or rank.
        # Scope all terms, not just the first raw term, to this column.
        for field in fields:
            expression = f'{field} : ({phrase})'
            for (rowid,) in db.execute(f'SELECT rowid FROM {table} WHERE {table} MATCH ?', (expression,)):
                matches.setdefault(rowid, set()).add(field)
        ordered = sorted(matches, key=lambda r: _ranking(docs[r - 1], len(matches[r])))
        yield qid, expected, [_key(docs[r - 1]) for r in ordered[:5]]


def reference():
    """Return exact wire bytes and fixed-query Hit@5/path metric breakdown.

    No arguments, file input, live retrieval, or disk database. No execution
    on importing this module; the caller explicitly invokes the reference.
    """
    docs = _unique()
    if len(CORPUS) != 12 or len(docs) != 11:
        raise ValueError('authored corpus cardinality changed')
    lines = ['search-quality/1', f'corpus\t{len(CORPUS)}\t{len(docs)}']
    metrics = {}
    with closing(sqlite3.connect(':memory:')) as db:
        for lane, fields in LANES:
            queries = []
            for qid, expected, keys in _lane_results(db, docs, lane, fields):
                lines.append(f'result\t{lane}\t{qid}\t{",".join(keys) or "-"}')
                queries.append({'id': qid, 'expected': expected, 'actual': keys, 'hit': expected in keys})
            metrics[lane] = {
                'hits': sum(query['hit'] for query in queries),
                'total': len(QUERIES),
                'queries': queries,
            }
    paths = []
    for qid, path, expected in PATHS:
        # Paths are authored strings, not filesystem accesses or FTS filters.
        found = sorted((doc for doc in docs if doc.path == path), key=lambda d: _ranking(d, 0))
        keys = [_key(doc) for doc in found[:5]]
        lines.append(f'result\tpath\t{qid}\t{",".join(keys) or "-"}')
        paths.append({'id': qid, 'expected': expected, 'actual': keys, 'hit': keys == ([] if expected is None else [expected])})
    metrics['path'] = paths
    return '\n'.join(lines).encode('ascii'), metrics
