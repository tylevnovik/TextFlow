// Verify the reviewed 2013 amendment, offline by default. See docs/consumer-source.md.
// The HTML argument is the original, unmodified MOFCOM response, never executed.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'

const csv = readFileSync(new URL('../resources/coach/consumer.csv', import.meta.url))
const hash = createHash('sha256').update(csv).digest('hex')
const digits = '〇一二三四五六七八九'
function title(n) {
  const tens = Math.floor(n / 10)
  const prefix = tens === 0 ? '' : (tens === 1 ? '' : digits[tens]) + '十'
  return '第' + prefix + (n % 10 ? digits[n % 10] : '') + '条'
}

// The reviewed source uses only Chinese punctuation. Fail on ASCII quotes,
// commas or unexpected markup instead of silently dropping a column or clause.
function extract(html) {
  assert.ok(html.includes('2013年10月25日') && html.includes('第二次修正'), '检查修正日期')
  const articles = []
  for (const [, raw] of html.matchAll(/<p>(.*?)<\/p>/gs)) {
    const paragraph = raw.replaceAll('&nbsp;', ' ').trim()
    if (!paragraph || paragraph === '<br />' || /^第[一二三四五六七八]章/.test(paragraph)) continue
    const heading = paragraph.match(/^(第[一二三四五六七八九十]+条)\s+(.+)$/)
    if (!heading && !articles.length) continue
    assert.doesNotMatch(paragraph, /[<>&",\r\n]/, '来源格式有变化，请核对正文')
    if (heading) {
      const index = articles.length + 1
      assert.equal(heading[1], title(index), '条号须连续')
      articles.push('A' + String(index).padStart(2, '0') + ',' + heading[1] + ',' + heading[2])
    } else {
      articles[articles.length - 1] += '　' + paragraph
    }
    if (heading?.[1] === '第六十三条') break
  }
  assert.equal(articles.length, 63)
  return ['id,title,text', ...articles, ''].join('\n')
}

const records = csv.toString('utf8').split('\n')
assert.equal(records.shift(), 'id,title,text')
assert.equal(records.pop(), '')
assert.equal(records.length, 63)
const hits = []
for (const [i, line] of records.entries()) {
  const id = 'A' + String(i + 1).padStart(2, '0')
  const cells = line.split(',')
  assert.equal(cells.length, 3, id)
  assert.equal(cells[0], id)
  assert.equal(cells[1], title(i + 1))
  assert.ok(cells[2].endsWith('。'), id)
  const count = cells[2].split('退货').length - 1
  if (count) hits.push([id, count])
}
assert.deepEqual(hits, [['A24', 4], ['A25', 4], ['A48', 1], ['A52', 1], ['A54', 2], ['A56', 1]])
assert.equal(hash, '24e55926fd52dec4cdd5ae6010af85dab23e2c604b959cdb0860d5e837014c0e')
if (process.argv[2]) {
  const source = extract(readFileSync(process.argv[2], 'utf8'))
  assert.ok(csv.equals(Buffer.from(source)), '来源与随包 CSV 不同，请逐条复核')
  console.log('商务部原页提取结果与随包 CSV 逐字节一致')
}
console.log('63 条法条，6 条包含「退货」，字面共 13 次。SHA-256', hash)
