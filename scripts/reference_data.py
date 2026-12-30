#!/usr/bin/env python3
"""Validate or regenerate the public NTRS reference databases. Python 3.11+, stdlib only.

By default nothing is downloaded or written. See docs/reference-data.md for
provenance, scope, and how to verify the pinned citations against NTRS.
"""

import argparse
from collections import Counter
from contextlib import closing
from datetime import date
import gzip
from hashlib import md5, sha256
import json
from pathlib import Path
import random
import re
import sqlite3
import time
from urllib.error import URLError
from urllib.request import urlopen

RESOURCES = Path(__file__).resolve().parents[1] / "resources"
WORKSPACE = RESOURCES / "bundled_sample_workspace"
CHECKSUMS = RESOURCES / "teaching-checksums.json"
REVISION = 9
SOURCE_SET = "nasa-ntrs-public"
TYPES = {"paper": "Conference Paper", "patent": "Other - Patent"}
LABELS = {"paper": "NASA NTRS 会议论文", "patent": "NASA NTRS 美国专利"}
ROLE = "NTRS 首位署名人所属机构"
DATE = "2026-12-29 13:00:00"
TABLES = (
    "schema_meta", "dictionary_sets", "dictionary_collections", "dictionary_tables",
    "artifacts", "corpus_documents", "result_tables", "dictionary_entries",
)

# Ordered references are pinned independently of the API's changing search rank.
IDS = {
    "paper": """
19930018521 19730019110 19730019127 19730019129 19730019398 19730023150 19730023155 19740004976
19740011911 19750012315 19750022466 19750022468 19750022469 19760004029 19760014418 19760020481
19770011152 19770013164 19780004078 19780009426 19780013498 19780018897 19780024332 19790001964
19790011826 19800005794 19800005871 19800006118 19800017092 19800017103 19800019368 19800021168
19800021179 19800021187 19800025490 19810018503 19820007147 19820008024 19820014472 19820020729
19820024810 19820024812 19820024815 19820024817 19820024819 19820024820 19820024821 19820024822
19830006252 19830007590 19830014029 19830024503 19830028186 19840003388 19840009075 19840011124
19840016951 19850008612 19850016809 19850018095 19850021976 19850024024 19860001739 19860002036
19860002667 19860005124 19860005125 19860006987 19860007129 19860013512 19860018168 19860018581
19860022385 19860022387 19860022441 19870000833 19870000937 19870001754 19870003629 19870008624
19870009632 19870011083 19870011106 19870011107 19870016995 19870019723 19880001763 19880013031
19880017250 19880019758 19880020613 19890001716 19890003518 19890008946 19890011585 19890014542
19890016836 19890018135 19900000786 19900000844 19900000851 19900002662 19900003208 19900003209
19900008709 19900012488 19900013105 19900013468 19900013640 19900013643 19900014083 19900016007
19900016983 19900017366 19900017837 19900018937 19900018966 19900067023 19900067033 19900067039
19900067041 19900067045 19900067046 19910001200 19910004340 19910005516 19910005861 19910012038
19910013721 19910013757 19910014757 19910014758 19910014764 19910014766 19910014830 19910015007
19910015756 19910016137 19910016148 19910016161 19910018197 19910018207 19910020091 19910020914
19910021158 19920004389 19920004893 19920013183 19920013236 19920021806 19920021816 19920022986
19930004495 19930005656 19930008234 19930008248 19930012227 19930012233 19930013008 19930013058
19930013089 19930015887 19930016148 19930016412 19930019591 19930019599 19930022368 19930022667
19930072877 19930074391 19940004712 19940006437 19940006924 19940006925 19940009318 19940010365
19940011090 19940011108 19940011144 19940011145 19940012049 19940016250 19940017094 19940017824
19940017836 19940019628 19940019874 19940021019 19950008465 19950010718 19950011793 19950012157
19950014100 19950016498 19950017486 19950017487 19950018110 19950021220 19950021230 19950023808
19950024428 19950025926 19960001997 19960002335 19960002336 19960002566 19960003686 19960003752
19960008424 19960021747 19960022467 19960045751 19970024562 19970025304 19970025633 19980073293
19980202029 19980202042 19980227624 19980227625 19980227630 19980236575 19980236732 19980236734
19980236736 19980236815 19990009643 19990108781 19990108784 19990108788 20000032359 20000080637
20000081042 20000081261 20030000770 20030018862 20030058922 20040074276 20050163122 20060026147
""".split(),
    "patent": """
19850021437 19830021409 19730007809 19730010692 19730012013 19730012014 19730017704 19730021744
19730023590 19730024664 19740005323 19740006977 19740007032 19740007033 19740009040 19740012746
19740012947 19740012978 19740013043 19740014927 19740014953 19740019569 19740019748 19740019753
19750004201 19750006942 19750011541 19750011580 19750011583 19750017052 19750019292 19760011314
19760011340 19760017465 19760022965 19760024402 19770003551 19770016006 19770018557 19770018558
19770021988 19770025311 19780005457 19780005931 19780006509 19780006946 19780007518 19780007937
19780010448 19780019459 19780021478 19780024504 19790002218 19790003694 19790004719 19790006177
19790006358 19790009117 19790012685 19790016261 19790025840 19800008061 19800012079 19800012656
19800015657 19800015944 19800018136 19800018686 19800020186 19810009363 19810015887 19810016624
19820003559 19820008522 19820011155 19820016196 19820016540 19820020740 19820021713 19820024836
19830002147 19830005308 19830010744 19830011326 19830012725 19830013678 19830020761 19830026033
19830028627 19840003853 19840014666 19840014861 19840014876 19840020521 19840025518 19840025694
19840025696 19840026634 19850013321 19850013829 19850020732 19850020952 19850021993 19850022163
19850026128 19850026316 19860010653 19860011176 19860011877 19860016718 19860018659 19860019260
19860019732 19860022794 19860023225 19860023655 19870005238 19870005538 19870007593 19870013826
19870014528 19870014549 19870016134 19870016429 19870018983 19880004968 19890004707 19890017029
19890019305 19900014834 19900016024 19910004381 19910005043 19910005275 19910006215 19910012121
19910012558 19910016526 19910022636 19920000967 19920007345 19920007590 19920012791 19920019328
19920019874 19920019879 19920019892 19920019915 19920022544 19920023768 19920023773 19920023778
19920023813 19930001868 19930001870 19930004230 19930004231 19930004523 19930005511 19930005514
19930009088 19930009089 19930009095 19930010930 19930012848 19930015413 19930019897 19940005143
19940006202 19940015723 19940015767 19940015832 19940015872 19940015905 19940016113 19940016118
19940018797 19940018836 19940019499 19940030861 19940030878 19940031242 19950007216 19950007767
19950007999 19950008105 19950009189 19950009545 19950016348 19950016628 19950016958 19950016973
19950017816 19950018884 19950018887 19950019920 19950021310 19950021422 19950021790 19950021942
19960000707 19960001604 19960001865 19960002224 19960003923 19960007137 19960034309 19960034310
19960034341 19970016303 19970016819 19970017310 19970023687 19970026580 19980028457 19980032579
19980203087 19990008487 19990008488 19990008582 19990008591 19990046071 19990046782 19990104279
19990106557 20000025503 20000030736 20000031393 20000031621 20000045698 20000090560 20000091025
20000091029 20010055270 20010073954 20020060124 20020089605 20030053082 20030053347 20050051577
""".split(),
}
# Same institution and year, two document types. Keep the five original records
# together so a reader can check the aggregation directly from the first page.
LANGLEY_1990 = ["19930018521", "19900014834", "19900017837", "19910005043", "19900018966"]
SOURCE_SHA256 = "754ecd9f41e15baa10e67315305e785e0cd0ce4aa56073972a6f26cab00114a8"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def encoded(data, *, pretty=False):
    value = json.dumps(data, ensure_ascii=False, sort_keys=True, allow_nan=False,
                       indent=2 if pretty else None, separators=None if pretty else (",", ":"))
    return value.encode("utf-8")


def project(record, kind):
    """Select title and factual citation metadata only. Never persist API responses."""
    number = str(record["id"])
    rights = record["copyright"]
    require(
        record["status"] == "CURATED"
        and record["distribution"] == "PUBLIC"
        and record["exportControl"]["isExportControl"] == "NO"
        and record["stiTypeDetails"] == TYPES[kind]
        and rights["determinationType"] == "GOV_PUBLIC_USE_PERMITTED"
        and all(rights[field] is False for field in (
            "containsIndication", "belongsToPublisher", "belongsToContractor",
            "belongsToAuthors", "containsThirdPartyMaterial",
        )), f"{number}: unexpected publication or distribution status",
    )
    affiliation = record["authorAffiliations"][0]
    org = affiliation["meta"]["organization"]["name"]
    require(affiliation["sequence"] == 0 and org.startswith(("NASA ", "Jet Propulsion", "JPL")),
            f"{number}: check first affiliation")
    publication = record["publications"][0]
    published = date.fromisoformat(
        (publication.get("publicationDate") or publication["issuePublicationDate"])[:10]
    )
    row = {
        "doc_id": f"NTRS-{number}", "title": record["title"], "year": published.year,
        "institution": org, "source": LABELS[kind], "category_or_tag": record["subjectCategories"][0],
        "ntrs_id": number, "source_url": f"https://ntrs.nasa.gov/citations/{number}",
        "publication_date": published.isoformat(), "sti_type": record["stiTypeDetails"],
        "institution_role": ROLE, "distribution": record["distribution"],
        "copyright": rights["determinationType"],
    }
    if kind == "patent":
        match = re.search(r"US[- ]PATENT[- ,:]+([0-9,]+)", rights["patent"], re.I)
        require(match and re.fullmatch(r"\d,?\d{3},?\d{3}", match[1]), f"{number}: US patent number")
        row["patent_number"] = "US" + match[1].replace(",", "")
    return row


def online(citation_id, kind):
    url = f"https://ntrs.nasa.gov/api/citations/{citation_id}"
    for attempt in range(3):
        try:
            with urlopen(url, timeout=30) as response:
                return project(json.load(response), kind)
        except (URLError, TimeoutError) as error:
            if attempt == 2:
                raise RuntimeError(f"Cannot verify {url}") from error
            time.sleep(2 ** (attempt + 1))


def mixed(rows):
    chosen = []
    for kind, group in rows.items():
        anchors = [v for v in group if v["ntrs_id"] in LANGLEY_1990]
        pool = [v for v in group if v["ntrs_id"] not in LANGLEY_1990]
        chosen.extend(anchors + random.Random(202603).sample(pool, 180 - len(anchors)))
    priority = {number: rank for rank, number in enumerate(LANGLEY_1990)}
    return sorted(chosen, key=lambda v: (priority.get(v["ntrs_id"], len(priority)), v["ntrs_id"]))


def kind_of(record):
    return next(kind for kind, name in TYPES.items() if name == record["sti_type"])


def validate_rows(rows):
    for kind in TYPES:
        records = rows[kind]
        numbers = [r["ntrs_id"] for r in records]
        require(numbers == IDS[kind] and len(set(numbers)) == 240, f"Changed {kind} selection")
        if kind == "patent":
            require(len({r["patent_number"] for r in records}) == 240, "Duplicate patent number")
        for row in records:
            number = row["ntrs_id"]
            require(re.fullmatch(r"\d{11}", number) and row["doc_id"] == "NTRS-" + number
                    and row["source_url"] == "https://ntrs.nasa.gov/citations/" + number
                    and kind_of(row) == kind and row["source"] == LABELS[kind]
                    and row["year"] == date.fromisoformat(row["publication_date"]).year
                    and 1973 <= row["year"] <= 2004 and row["title"].strip()
                    and row["institution"].strip(), f"Invalid source row {number}")
    actual = sha256(encoded(rows)).hexdigest()
    require(actual == SOURCE_SHA256, f"Review changes to NTRS metadata before updating: {actual}")


def stored(path):
    with closing(sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        for key, title, year, institution, source, category, extra in db.execute(
            "SELECT doc_id, title, year, institution, source, category_or_tag, extra_metadata_json "
            "FROM corpus_documents ORDER BY row_order"
        ):
            row = {k: v for k, v in json.loads(extra).items() if not k.startswith("_")}
            row.update(doc_id=key, title=title, year=year, institution=institution,
                       source=source, category_or_tag=category)
            yield row


def documents(records, sources):
    positions = Counter()
    mapped = {"doc_id", "title", "year", "institution", "source", "category_or_tag"}
    for index, row in enumerate(records):
        kind = kind_of(row)
        positions[kind] += 1
        extra = {k: v for k, v in row.items() if k not in mapped}
        extra.update(_title_origin="field", _title_field="title", _body_fields=["title"],
                     _source_file_name=sources[kind], _source_row_index=positions[kind])
        title = row["title"]
        # The existing v2 importer's document deduplication field, not the integrity digest.
        raw_hash = md5(title.encode("utf-8"), usedforsecurity=False).hexdigest()
        yield (
            row["doc_id"], row["doc_id"], f"ntrs-{kind}", "en", title, title,
            row["year"], row["source"], None, row["institution"], None, row["category_or_tag"],
            None, encoded(extra).decode("utf-8"), "ready", raw_hash, index,
        )


def digests(db):
    """Match tools/native-dist/src/resources.rs, independent of SQLite page layout."""
    result = {}
    for table in TABLES:
        digest = sha256()
        for row in db.execute(f"SELECT * FROM main.{table} ORDER BY 1"):
            for value in row:
                if value is None:
                    digest.update(b"N")
                    continue
                tag = {str: b"T", bytes: b"B", int: b"I"}[type(value)]
                data = value if isinstance(value, bytes) else str(value).encode("utf-8")
                digest.update(tag + len(data).to_bytes(4, "little"))
                digest.update(data)
        result[table] = digest.hexdigest()
    return result


def build(directory, records, blank, rebuild, order):
    info = read(directory / "project.json")
    sample = info["settings"]["sample_project"]
    require(sample["order"] == order and sample["data_revision"] == REVISION
            and info["document_count"] == len(records)
            and info["import_template"] == read(directory / "metadata/import_template.json")
            and info["import_template"]["text_build"]["fields"] == ["title"],
            f"Unexpected project metadata: {directory.name}")
    nodes = {n["node_type"]: n["config"] for n in info["workflow_definitions"][0]["nodes"]}
    sample_node = nodes["sample_corpus"]
    require(len(nodes) == 34 and sample_node["sample_mode"] == "random"
            and sample_node["sample_size"] == (180, 180, 260)[order - 1]
            and sample_node["seed"] == 202600 + order
            and nodes["focus_terms"]["max_terms"] == (8, 80, 60)[order - 1],
            f"Review changes to reference analysis settings: {directory.name}")
    sources = {s["source_profile"].removeprefix("ntrs-"): s["name"] for s in info["source_files"]}
    require(sources == {kind: f"ntrs-{order:02}-{kind}.json" for kind in map(kind_of, records)},
            f"Unexpected source files: {directory.name}")
    files = {name: [r for r in records if kind_of(r) == kind] for kind, name in sources.items()}
    require({f["name"]: f["row_count"] for f in info["source_files"]}
            == {k: len(v) for k, v in files.items()}, f"Bad source counts: {directory.name}")
    rows = list(documents(records, sources))
    path = directory / "seed.db"
    with closing(sqlite3.connect(":memory:", uri=True)) as db:
        db.deserialize(blank)
        if rebuild:
            db.execute("ATTACH DATABASE ':memory:' AS seed")
            for table in ("corpus_documents", "dictionary_entries", "result_tables"):
                db.execute(f"CREATE TABLE seed.{table} AS SELECT * FROM main.{table} LIMIT 0")
            db.execute("INSERT INTO seed.result_tables SELECT * FROM main.result_tables")
            db.execute("UPDATE seed.result_tables SET updated_at=?", (DATE,))
            db.executemany("INSERT INTO seed.corpus_documents VALUES (" + ",".join("?" * 17) + ")", rows)
            db.commit()
        else:
            db.execute("ATTACH DATABASE ? AS seed", (path.resolve().as_uri() + "?mode=ro",))
        require(db.execute("PRAGMA seed.quick_check").fetchone() == ("ok",), f"Broken {path}")
        require(db.execute("SELECT * FROM seed.corpus_documents ORDER BY row_order").fetchall() == rows,
                f"Documents differ from the pinned projection in {path}")
        require(db.execute("SELECT COUNT(*) FROM seed.dictionary_entries").fetchone() == (0,),
                f"Unexpected custom terms in {path}")
        db.executescript("""
            DELETE FROM main.result_tables;
            INSERT INTO main.corpus_documents SELECT * FROM seed.corpus_documents;
            INSERT OR REPLACE INTO main.dictionary_entries SELECT * FROM seed.dictionary_entries;
            INSERT INTO main.result_tables SELECT * FROM seed.result_tables;
        """)
        require(db.execute("PRAGMA main.quick_check").fetchone() == ("ok",), f"Cannot restore {path}")
        checksum = digests(db)
        seed = db.serialize(name="seed") if rebuild else None
    return checksum, seed, files


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--online", action="store_true", help="verify every citation against NASA NTRS")
    source.add_argument("--from-json", type=Path, help="read previously exported source records")
    parser.add_argument("--export-json", type=Path, help="save the four source files in a new directory")
    parser.add_argument("--rebuild", action="store_true", help="regenerate the seeds and typed checksums")
    args = parser.parse_args()

    bundled = read(WORKSPACE / "bundled_workspace.json")
    require(bundled["source_set"] == SOURCE_SET and bundled["builtin_samples_revision"] == REVISION,
            "Unexpected bundled workspace")
    projects = sorted((WORKSPACE / "projects").glob("*.tfproj"))
    require(len(projects) == 3, "Expected three reference projects")
    rows = {}
    for index, kind in enumerate(TYPES):
        if args.online:
            rows[kind] = [online(number, kind) for number in IDS[kind]]
        elif args.from_json:
            rows[kind] = read(args.from_json / f"ntrs-{index + 1:02}-{kind}.json")
        else:
            rows[kind] = list(stored(projects[index] / "seed.db"))
    validate_rows(rows)
    print(f"{sum(map(len, rows.values()))} unique NTRS citations verified")
    checks, seeds, files = {}, {}, {}
    blank = gzip.decompress((WORKSPACE / "blank" / "project.db.gz").read_bytes())
    for order, (directory, records) in enumerate(
        zip(projects, [*rows.values(), mixed(rows)], strict=True), 1
    ):
        checksum, seed, exports = build(directory, records, blank, args.rebuild, order)
        checks[directory.name] = checksum
        seeds[directory / "seed.db"] = seed
        files.update(exports)
        print(f"{directory.name}: {len(records)} records")
    if args.rebuild:
        for destination, data in seeds.items():
            destination.write_bytes(data)
        CHECKSUMS.write_bytes(encoded(checks, pretty=True) + b"\n")
    else:
        require(read(CHECKSUMS) == checks, "Restored teaching table digest mismatch")
    if args.export_json:
        args.export_json.mkdir(parents=True)
        for name, rows_for_source in files.items():
            (args.export_json / name).write_bytes(encoded(rows_for_source, pretty=True) + b"\n")


if __name__ == "__main__":
    main()
