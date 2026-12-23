/**
 * Значки для пунктов меню проводника.
 *
 * У каждого пункта должен быть свой знак, а не логотип на всех четырёх: логотип
 * отвечает на вопрос «чьё это меню», а человек в этот момент спрашивает другое —
 * «что делает вот эта строка». Четыре одинаковых значка не отвечают ни на что и
 * читаются как украшение.
 *
 * Рисуем теми же фигурами, что и в самом сервисе: облако со стрелкой, звено
 * цепи, круговые стрелки, щит. Человек, видевший их в консоли, узнаёт их здесь
 * без чтения.
 *
 * На выходе — `.ico`, потому что меню просит именно ресурс-значок внутри
 * библиотеки, а не картинку.
 *
 *   node scripts/build-menu-icons.mjs
 */
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import sharp from 'sharp'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const out = join(root, 'apps/shell-ext/assets')
await mkdir(out, { recursive: true })

/** Фирменный синий — тот же, что у кнопок в консоли. */
const BRAND = '#2E8BFF'

/*
  Обводкой, а не заливкой.

  Меню бывает и тёмным, и светлым, а один и тот же значок должен читаться в
  обоих. Тонкая цветная линия работает на любом фоне; сплошная фигура на светлом
  превращается в кляксу.
*/
const wrap = (body) =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none"
     stroke="${BRAND}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
     ${body}
   </svg>`

const GLYPHS = {
  // Облако со стрелкой вверх — «в облако».
  upload: wrap(`
    <path d="M12 13v8"/><path d="m8 17 4-4 4 4"/>
    <path d="M4.393 15.269A7 7 0 1 1 15.71 8h1.79a4.5 4.5 0 0 1 2.436 8.284"/>`),
  // Звено цепи — «переслать ссылкой».
  link: wrap(`
    <path d="M9 17H7A5 5 0 0 1 7 7h2"/><path d="M15 7h2a5 5 0 1 1 0 10h-2"/>
    <line x1="8" x2="16" y1="12" y2="12"/>`),
  // Круговые стрелки — «синхронизировать».
  sync: wrap(`
    <path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/>
    <path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>`),
  // Щит — «запустить в песочнице».
  shield: wrap(`
    <path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>`),
}

/*
  ICO — это каталог картинок, а не картинка.

  Шесть байт заголовка, по шестнадцать на запись, дальше сами картинки подряд.
  Внутри PNG: так формат разрешает с Vista, и файл выходит втрое легче.
*/
function ico(images) {
  const head = Buffer.alloc(6)
  head.writeUInt16LE(0, 0)
  head.writeUInt16LE(1, 2)
  head.writeUInt16LE(images.length, 4)

  let offset = 6 + images.length * 16
  const dir = []
  for (const { size, data } of images) {
    const e = Buffer.alloc(16)
    e.writeUInt8(size >= 256 ? 0 : size, 0)
    e.writeUInt8(size >= 256 ? 0 : size, 1)
    e.writeUInt16LE(1, 4)
    e.writeUInt16LE(32, 6)
    e.writeUInt32LE(data.length, 8)
    e.writeUInt32LE(offset, 12)
    dir.push(e)
    offset += data.length
  }
  return Buffer.concat([head, ...dir, ...images.map((i) => i.data)])
}

// Размеры под все масштабы экрана: меню на 200% просит вдвое больший значок.
const SIZES = [16, 20, 24, 32, 48, 64]

for (const [name, svg] of Object.entries(GLYPHS)) {
  const images = []
  for (const size of SIZES) {
    const data = await sharp(Buffer.from(svg), { density: 384 })
      .resize(size, size)
      .png({ compressionLevel: 9 })
      .toBuffer()
    images.push({ size, data })
  }
  await writeFile(join(out, `menu-${name}.ico`), ico(images))
}

// Знак самого CudBox для корневого пункта — тот же, что у программы.
const mark = await readFile(join(root, 'apps/desktop-rs/assets/cuddrive.ico'))
await writeFile(join(out, 'cuddrive.ico'), mark)

/*
  Список ресурсов для сборки.

  Номера здесь и номера в `lib.rs` — одно и то же место, разнесённое по двум
  файлам, и разойтись им нельзя: расхождение даёт не ошибку, а молча пустой
  значок. Поэтому файл пишется отсюда, а не правится руками.
*/
const RC = [
  '// Собирается scripts/build-menu-icons.mjs — руками не править.',
  '1 ICON "cuddrive.ico"',
  '2 ICON "menu-upload.ico"',
  '3 ICON "menu-link.ico"',
  '4 ICON "menu-sync.ico"',
  '5 ICON "menu-shield.ico"',
  '',
].join('\n')
await writeFile(join(out, 'app.rc'), RC)

console.log('значки меню собраны:', Object.keys(GLYPHS).join(', '), '+ знак CudBox')
