"""Self-contained example data for the redistributable native build.

These are original generated rows with WoS and IncoPat *field names*. This
module never reads exports, global seed overrides, or the private sample folder.
"""
from __future__ import annotations

import csv
from pathlib import Path

from .seed_sources import SampleSeedSource


NOTICE = "教学模拟数据，由 TextFlow 生成。文献与专利记录均为虚构，仅用于演示字段映射和分析流程。"
TOPICS = [
    ("magnet collection", "磁体回收"), ("material sorting", "材料分选"),
    ("supply tracking", "供应链追踪"), ("component reuse", "零件复用"),
    ("resource planning", "资源规划"), ("quality inspection", "质量检测"),
    ("repair networks", "维修网络"), ("recycling logistics", "循环物流"),
]
MATERIALS = [("neodymium", "钕"), ("praseodymium", "镨"), ("dysprosium", "镝"), ("terbium", "铽")]
REGIONS = [("North", "北湾"), ("River", "长河"), ("Forest", "林港"), ("Spring", "泉城"), ("Island", "海岛")]


def _records(index: int) -> tuple[dict, dict]:
    year = 2015 + (index * 7 + index // 24) % 11
    theme, topic = TOPICS[(index + index // 15) % len(TOPICS)]
    material, metal = MATERIALS[(index // 3 + year) % len(MATERIALS)]
    related, adjacent = TOPICS[(index + 3 + year % 3) % len(TOPICS)]
    region, city = REGIONS[(index * 3 + index // 8) % len(REGIONS)]
    series = index + 1
    paper = {
        "UT": f"DEMO-W-{series:05}", "PY": year,
        "TI": f"Rare earth {theme} in the {region} network · case {series}",
        "AB": (f"A teaching example comparing {theme} and {related} in the circular economy. "
               f"The simulated {region} network tracks {material} components from collection to repair. "
               f"Case {series} groups the records by component type and operating year."),
        "DE": f"{material}; {theme}; {related}", "ID": "rare earth; circular economy",
        "AU": f"Demo Team {1 + index % 12}", "C1": f"{region} Teaching Lab",
        "SO": "TextFlow Example Papers", "WC": "Materials management", "DT": "Teaching case",
    }
    patent = {
        "公开（公告）号": f"DEMO-P-{series:05}", "公开（公告）日": f"{year}-0{1 + index % 9}-15",
        "标题 (中文)": f"面向{topic}的稀土部件数字档案系统 · 教学案例 {series}",
        "摘要 (中文)": (f"本虚构案例展示{city}示范中心的{topic}流程，记录含{metal}磁体的来源、使用年限与流向。"
                      f"系统按批次关联{adjacent}和材料档案，为循环利用提供可追溯的记录。"),
        "申请人": f"{city}示范中心", "发明人": f"教学小组{1 + index % 10}",
        "IPC": f"DEMO-{index % 6}", "技术功效短语": f"{topic}；{adjacent}；稀土磁体；循环利用",
        "引证专利": f"DEMO-P-{series-3:05}" if series > 3 else "",
        "被引证次数": index % 9, "引证次数": 1 if series > 3 else 0,
    }
    return paper, patent


def generate_sources(directory: Path, count: int) -> list[SampleSeedSource]:
    if count <= 0:
        raise ValueError("教学样本数量必须为正数")
    sources = []
    for col, profile in enumerate(("wos", "incopat")):
        path = directory / f"teaching-{profile}.csv"
        with path.open("x", newline="", encoding="utf-8-sig") as output:
            writer = csv.DictWriter(output, fieldnames=list(_records(0)[col]))
            writer.writeheader()
            writer.writerows(_records(index)[col] for index in range(count))
        sources.append(SampleSeedSource(f"{profile}-rare-earth", profile, path, "approved", NOTICE))
    return sources
