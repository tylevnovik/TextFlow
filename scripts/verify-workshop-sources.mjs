// Verify the pinned selections offline. Pass --online or a directory of original
// HTML responses to reconstruct all 54 rows in memory. See docs/workshop-sources.md.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

const ministry = 'https://policy.mofcom.gov.cn/claw/clawContent.shtml?id='
const sets = [
  {
    csv: 'transport.csv', prefix: 'T', phrase: '轨道交通', hits: [9, 12],
    sha256: 'b2ab25f234bd2d32b98a8e94fa6ca6d73ee3a296c22b526dcfe226091146bae3',
    sources: [
      {
        file: 't2018.html', url: 'https://xxgk.mot.gov.cn/jigou/fgs/202006/t20200623_3307960.html',
        title: '城市轨道交通运营管理规定', agency: '交通运输部', date: '2018年5月21日',
        issue: '交通运输部令2018年第8号',
        select: '三 十八 二十三 二十四 二十五 二十六 二十八 三十九 四十七',
      },
      {
        file: 'tpub.html', url: 'https://www.mee.gov.cn/zcwj/gwywj/202410/t20241024_1090023.shtml',
        title: '城市公共交通条例', agency: '国务院', date: '2024年10月17日',
        issue: '国务院令第793号',
        select: '二 八 十五 十七 二十 二十一 二十三 二十六 三十.一',
      },
    ],
  },
  {
    csv: 'batteries.csv', prefix: 'P', phrase: '综合利用', hits: [18, 20],
    sha256: '01670ce0f4158a63df7773bfc84c5089ac24f1ad0499e7076d61ac6c8d196266',
    sources: [
      {
        file: 'pb.html', url: ministry + '105536',
        title: '新能源汽车废旧动力电池回收和综合利用管理暂行办法',
        agency: '工业和信息化部、国家发展改革委、生态环境部、交通运输部、商务部、市场监管总局',
        date: '2025-12-31', issue: '市场监管总局令第73号',
        select: '五 二 四 六 八 十一 十二 十三.一 十六.一 十七.二 十八.一 十八.二 十九 二十 二十二 二十三 二十五.一 四十九',
      },
    ],
  },
  {
    csv: 'institutions.csv', prefix: 'R', phrase: '海绵城市', hits: [18, 37],
    sha256: '25b948e81b12fe8b30f5062c85e915c11a28ad682389435f92949075b941e413',
    sources: [
      {
        file: 'rh.html', url: ministry + '99350',
        title: '杭州市海绵城市建设管理办法', agency: '杭州市人民政府',
        date: '2023-08-24', issue: '杭州市人民政府令第339号',
        select: '二十五.一 二十七.一 十九 十一 十四 十七',
      },
      {
        file: 'ra.html', url: ministry + '94652',
        title: '遂宁市海绵城市建设管理条例', agency: '遂宁市人民代表大会常务委员会',
        date: '2021-11-29', issue: '遂宁市第八届人民代表大会常务委员会公告第1号',
        select: '一 三 十一 十二 十九 二十四',
      },
      {
        file: 'rp.html', url: ministry + '105477',
        title: '平凉市海绵城市建设管理条例', agency: '平凉市人民代表大会常务委员会',
        date: '2023-10-30', issue: '平凉市人民代表大会常务委员会公告第7号',
        select: '五 三 七 十五 十七 二十三',
      },
    ],
  },
]

async function extract(source, mode) {
  let html
  if (mode === '--online') {
    const response = await fetch(source.url, { signal: AbortSignal.timeout(30000) })
    assert.ok(response.ok, `${source.url} HTTP ${response.status}`)
    html = await response.text()
  } else {
    html = readFileSync(join(mode, source.file), 'utf8')
  }
  const plain = raw => raw.replace(/<[^>]+>/g, '').replaceAll('&nbsp;', '\u00a0').trim()
  const header = plain(html).replace(/\s/g, '')
  for (const field of [source.title, source.issue, source.date]) {
    assert.ok(header.includes(field), `${source.file} 缺少${field}，请复核来源版本`)
  }
  const articles = new Map()
  let paragraphs
  for (const [, raw] of html.matchAll(/<p\b[^>]*>(.*?)<\/p>/gis)) {
    const text = plain(raw)
    if (!text) continue
    const heading = text.match(/^(第[一二三四五六七八九十]+条)\s*(.*)$/s)
    if (heading) {
      assert.ok(!articles.has(heading[1]), source.file + ' 条号重复 ' + heading[1])
      paragraphs = [heading[2]]
      articles.set(heading[1], paragraphs)
    } else if (/^第[一二三四五六七八九十]+章/.test(text)) {
      paragraphs = undefined
    } else {
      paragraphs?.push(text)
    }
  }
  return articles
}

const mode = process.argv[2]
assert.ok(process.argv.length <= 3 && (!mode?.startsWith('-') || mode === '--online'),
  'node scripts/verify-workshop-sources.mjs [--online | HTML目录]')
for (const set of sets) {
  const bytes = readFileSync(new URL('../resources/coach/' + set.csv, import.meta.url))
  const rows = bytes.toString('utf8').split('\n')
  assert.equal(rows.shift(), '编号,标题,摘要,年份,机构')
  assert.equal(rows.pop(), '')
  assert.equal(rows.length, 18, set.csv)
  const hits = [0, 0]
  let index = 0
  for (const source of set.sources) {
    const articles = mode && await extract(source, mode)
    for (const selection of source.select.split(' ')) {
      const [number, part] = selection.split('.')
      const article = '第' + number + '条'
      const title = '《' + source.title + '》' + article + (part ? '第' + part + '款' : '')
      const id = set.prefix + String(++index).padStart(2, '0')
      const text = rows[index - 1].split(',')[2]
      assert.match(text, /^[^<>&",\r\n]+。$/u, id)
      let original = text
      if (articles) {
        const paragraphs = articles.get(article)
        assert.ok(paragraphs, title)
        assert.equal(paragraphs.length > 1, Boolean(part), title + ' 请核对分款')
        original = paragraphs[part ? '一二'.indexOf(part) : 0]
        assert.ok(original, title)
      }
      const expected = [id, title, original, source.date.slice(0, 4), source.agency].join(',')
      assert.equal(rows[index - 1], expected, id + ' ' + title)
      hits[0] += title.split(set.phrase).length - 1
      hits[1] += original.split(set.phrase).length - 1
    }
  }
  assert.equal(index, rows.length)
  assert.deepEqual(hits, set.hits, set.csv)
  const hash = createHash('sha256').update(bytes).digest('hex')
  assert.equal(hash, set.sha256, set.csv)
  console.log(set.csv, mode ? '18 行与原页一致' : '18 行离线核验通过', hash)
}
