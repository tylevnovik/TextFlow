"use strict";
(() => {
  const $ = id => document.getElementById(id);
  const lanes = [
    ["backlog", "待规划"], ["planned", "已计划"], ["in-progress", "进行中"],
    ["blocked", "阻塞"], ["review", "待验收"], ["done", "已完成"]
  ];
  const labels = new Map(lanes);
  // Owner names are single-line text without control characters.
  const unassigned = "\u0001unassigned";
  let report = JSON.parse($("snapshot").textContent);
  let selected = null;
  let filter = "";
  let loading = false;
  const linked = location.protocol === "file:" && location.pathname.endsWith("/textflow-board/index.html");
  $("refresh").hidden = !linked;
  const drawer = $("drawer");

  function node(type, text, cls) {
    const el = document.createElement(type);
    if (cls) el.className = cls;
    if (text !== undefined) el.textContent = text;
    return el;
  }
  function time(value, compact = false) {
    return new Date(value).toLocaleString("zh-CN", {
      year: compact ? undefined : "numeric", month: "2-digit", day: "2-digit",
      hour: "2-digit", minute: "2-digit", hour12: false
    });
  }
  const needsHelp = t => t.status === "blocked" || t.conflicts.length || t.waiting_on.length;
  const summary = t => {
    if (!t.owner && t.status === "done") return t.accept || t.evidence;
    if (t.status === "backlog") return t.progress || t.accept || t.plan;
    return t.blocker || t.evidence || t.progress || t.plan || t.accept;
  };
  function tags(t) {
    const group = node("span", undefined, "tags");
    group.append(node("span", t.module, "tag"));
    if (t.ready) group.append(node("span", "可认领", "tag go"));
    if (t.waiting_on.length) group.append(node("span", "等待 " + t.waiting_on.length + " 项", "tag warn"));
    if (t.conflicts.length) group.append(node("span", "范围重叠 " + t.conflicts.length, "tag warn"));
    if (["backlog","planned"].includes(t.status) && (!t.scope.length || !t.accept)) {
      group.append(node("span", !t.scope.length ? "待定范围" : "待定验收", "tag"));
    }
    return group;
  }
  function card(t) {
    const button = node("button", undefined, "card");
    button.id = "task-" + t.id;
    const meta = node("span", undefined, "meta");
    meta.append(node("span", t.id, "code"), node("span", t.priority, "priority " + t.priority.toLowerCase()));
    const byline = node("span", undefined, "byline");
    byline.append(node("span", t.owner || (t.status === "done" ? "历史补录" : "未分配"), "owner"),
      node("span", time(t.updated_at, true)));
    button.append(meta, node("span", t.title, "title"), node("span", summary(t), "summary"), tags(t), byline);
    button.addEventListener("click", () => open(t.id));
    return button;
  }

  function options(id, label, choices) {
    const select = $(id);
    const before = select.value;
    select.replaceChildren(new Option(label, ""));
    for (const value of [...new Set(choices.filter(Boolean))].sort()) {
      select.add(new Option(value, value));
    }
    if (id === "owner") select.add(new Option("未分配", unassigned));
    if ([...select.options].some(o => o.value === before)) select.value = before;
  }

  function draw() {
    const owner = $("owner").value, module = $("module").value;
    const query = $("search").value.trim().toLowerCase();
    const matches = report.tasks.filter(t => {
      if (owner === unassigned ? (t.owner || t.status === "done") : owner && owner !== t.owner) return false;
      if (module && t.module !== module) return false;
      if (filter === "ready" && !t.ready || filter === "blocked" && !needsHelp(t)) return false;
      return !query || [t.id,t.title,t.module,t.owner,t.plan,t.progress,t.accept,t.blocker,t.evidence,t.branch,t.commit,
        ...t.scope,...t.depends_on].join(" ").toLowerCase().includes(query);
    });
    $("ready").setAttribute("aria-pressed", filter === "ready");
    $("blocked").setAttribute("aria-pressed", filter === "blocked");
    $("clear").hidden = !(filter || owner || module || query);
    $("found").textContent = report.tasks.length
      ? matches.length + " / " + report.tasks.length + " 项 · 按优先级排列"
      : "还没有任务，查看登记方法即可开始";
    const focus = document.activeElement?.id;
    const board = $("board");
    board.replaceChildren();
    for (const [status, title] of lanes) {
      const lane = node("section", undefined, "lane");
      lane.dataset.status = status;
      const items = matches.filter(t => t.status === status);
      const h = node("h2", title);
      h.append(node("span", items.length, "count"));
      lane.append(h);
      if (items.length) lane.append(...items.map(card));
      else lane.append(node("div", $("clear").hidden ? "暂无任务" : "无匹配项", "empty"));
      board.append(lane);
    }
    if (focus?.startsWith("task-") && !drawer.open) $(focus)?.focus({preventScroll: true});
  }

  function paint() {
    const all = report.tasks;
    options("owner", "全部负责人", all.map(t => t.owner));
    options("module", "全部模块", all.map(t => t.module));
    const done = all.filter(t => t.status === "done").length;
    const ratio = all.length ? Math.round(done * 100 / all.length) : 0;
    $("ratio").textContent = ratio + "%";
    $("total").textContent = done + " / " + all.length + " 项已完成";
    $("progress").style.width = ratio + "%";
    const count = s => all.filter(t => t.status === s).length;
    $("metrics").textContent = count("in-progress") + " 项进行中　·　" + all.filter(needsHelp).length
      + " 项需协调　·　" + count("review") + " 项待验收";
    const latest = all.reduce((last,t) => t.updated_at > last ? t.updated_at : last, "");
    $("updated").textContent = latest ? "最近登记 " + time(latest) + "（本地时间）" : "等候首次登记";
    $("revision").textContent = "rev " + report.revision;
    draw();
  }

  function snippet(value) {
    const box = node("div", undefined, "snippet");
    const code = node("code", value);
    const copy = node("button", "复制");
    copy.onclick = async () => {
      try {
        await navigator.clipboard.writeText(value);
        copy.textContent = "已复制";
      } catch {
        const range = document.createRange();
        range.selectNodeContents(code);
        getSelection().removeAllRanges();
        getSelection().addRange(range);
        copy.textContent = "请手动复制";
      }
      setTimeout(() => { copy.textContent = "复制"; }, 2300);
    };
    box.append(code, copy);
    return box;
  }

  function open(id) {
    selected = id;
    const body = $("detail");
    body.replaceChildren();
    const title = node("h2");
    title.id = "drawerTitle";
    const t = report.tasks.find(x => x.id === id);
    if (!t) {
      title.textContent = "登记与更新";
      body.append(node("span", "TEXTFLOW / CLI", "kicker"), title,
        node("p", "看板从本地共享任务库读取数据。请在对应工作树的 PowerShell 中登记。先设置本次任务的唯一负责人名称，示例中的名称和内容需要换成实际值。"),
        snippet("$env:TEXTFLOW_AGENT = 'editor-1'"),
        node("h3", "查询可认领的任务"), snippet("cargo xtask board list --ready"),
        node("h3", "登记新任务"), snippet('cargo xtask board add "任务标题" --module 模块名 --scope 相对路径 --accept "验收标准" --planned'),
        node("h3", "认领与更新"), snippet('cargo xtask board claim TF-001'),
        snippet('cargo xtask board update TF-001 "本轮进展和下一步"'),
        node("p", "执行前先核对实际编号、写入范围和依赖。详见 docs/architecture/board.md。"));
    } else {
      title.textContent = t.title;
      const info = node("dl");
      function row(label, value) {
        if (!value) return;
        const dd = node("dd");
        dd.append(value);
        info.append(node("dt",label), dd);
      }
      function links(label, ids) {
        if (!ids.length) return;
        const group = node("div");
        for (const id of ids) {
          const target = report.tasks.find(x => x.id === id);
          const jump = node("button", id + " · " + (target?.title || "") + " ↗", "jump");
          jump.onclick = () => open(id);
          group.append(jump);
        }
        row(label,group);
      }
      row("负责人", t.owner || (t.status === "done" ? "历史补录" : "未分配"));
      row("阻塞原因", t.blocker);
      row("执行计划", t.plan);
      row("当前进展", t.progress);
      row("验收标准", t.accept || "待补充");
      row("验收证据", t.evidence);
      row("写入范围", t.scope.join(" · ") || "待补充");
      links("等待完成", t.waiting_on);
      links("范围重叠", t.conflicts);
      links("前置任务", t.depends_on.filter(x => !t.waiting_on.includes(x)));
      links("后续任务", report.tasks.filter(x => x.depends_on.includes(id)).map(x => x.id));
      row("工作分支", t.branch);
      row("基线提交", t.base);
      row("关联提交", t.commit);
      row("登记时间", time(t.created_at));
      row("最后更新", time(t.updated_at));
      body.append(node("span", t.id + " / " + t.priority + " / " + labels.get(t.status) + " / v" + t.version, "kicker"),
        title, tags(t), info, node("h3", "查询任务"), snippet("cargo xtask board show " + id));
      if (t.ready) body.append(snippet("cargo xtask board claim " + id + " --if-version " + t.version));
      body.append(node("h3", "登记历史"));
      for (const e of [...t.history].reverse()) {
        const block = node("article", undefined, "event");
        block.append(node("strong", e.action + " · " + e.actor), node("span", time(e.at) + " · " + e.branch + " · v" + e.version), node("p", e.note));
        body.append(block);
      }
    }
    if (!drawer.open) drawer.showModal();
    drawer.scrollTop = 0;
    $("close").focus({ preventScroll: true });
  }

  $("search").oninput = draw;
  $("owner").onchange = $("module").onchange = draw;
  $("help").onclick = () => open(null);
  $("close").onclick = () => drawer.close();
  drawer.addEventListener("close", () => {
    if (selected) $("task-" + selected)?.focus({preventScroll: true});
    selected = null;
  });
  drawer.addEventListener("click", e => { if (e.clientX < drawer.getBoundingClientRect().left) drawer.close(); });
  document.addEventListener("keydown", e => {
    if (e.key === "/" && !drawer.open && document.activeElement !== $("search") && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault(); $("search").focus();
    }
  });
  for (const id of ["ready","blocked"]) {
    $(id).onclick = () => { filter = filter === id ? "" : id; draw(); };
  }
  for (const id of ["kanban","list"]) {
    $(id).onclick = () => {
      $("kanban").setAttribute("aria-pressed", id === "kanban");
      $("list").setAttribute("aria-pressed", id === "list");
      $("board").classList.toggle("rows", id === "list");
    };
  }
  $("clear").onclick = () => {
    filter = "";
    $("search").value = $("owner").value = $("module").value = "";
    draw();
  };
  // A standalone copy retains its embedded snapshot. In the shared directory
  // the adjacent, atomically replaced file supplies updates without a server.
  window.receiveTextFlowBoard = next => {
    if (next.revision < report.revision) {
      $("fresh").textContent = "等待视图更新";
      $("fresh").className = "";
      return;
    }
    if (next.revision > report.revision) {
      report = next;
      paint();
      // A predecessor or scope owner can change without this task receiving a new version.
      if (drawer.open && selected) {
        const position = drawer.scrollTop;
        open(selected);
        drawer.scrollTop = position;
      }
    }
    $("fresh").textContent = "本地同步";
    $("fresh").className = "live";
  };
  function refresh() {
    if (loading || !linked) return;
    loading = true;
    const script = node("script");
    script.src = "./updates.js?t=" + Date.now();
    script.onload = () => { script.remove(); loading = false; };
    script.onerror = () => {
      $("fresh").textContent = "本地快照";
      $("fresh").className = "";
      script.remove(); loading = false;
    };
    document.head.append(script);
  }
  $("refresh").onclick = refresh;
  document.addEventListener("visibilitychange", () => { if (!document.hidden) refresh(); });
  paint();
  refresh();
  if (linked) setInterval(() => { if (!document.hidden) refresh(); }, 5000);
})();
