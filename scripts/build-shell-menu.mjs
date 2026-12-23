/**
 * Собирает раскладку для верхнего меню проводника Windows 11.
 *
 * Что здесь происходит и зачем именно так:
 *
 * Верхний этаж меню читает только COM-обработчики, объявленные в пакете
 * приложения. Пакет мы делаем **разреженным**: он регистрирует одни объявления,
 * а файлы остаются лежать снаружи, там, куда их поставили. Обычный MSIX
 * запустил бы программу в контейнере, а ей нужны настоящие диски.
 *
 * Раскладка — это папка, на которую Windows будет ссылаться всю жизнь
 * регистрации. Поэтому в ней должно лежать всё сразу: сама программа,
 * библиотека-обработчик, значки и манифест.
 *
 *   node scripts/build-shell-menu.mjs
 */
import { copyFile, mkdir, readFile, writeFile } from 'node:fs/promises'
import { existsSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import sharp from 'sharp'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const out = join(root, 'apps/desktop-rs/target/menu')

const NEEDED = [
  ['apps/desktop-rs/target/release/cuddrive.exe', 'cuddrive.exe', 'программа'],
  ['apps/shell-ext/target/release/cuddrive_shell.dll', 'cuddrive_shell.dll', 'обработчик меню'],
]

await mkdir(join(out, 'Assets'), { recursive: true })

for (const [from, to, what] of NEEDED) {
  const src = join(root, from)
  if (!existsSync(src)) {
    console.error(`не хватает: ${what} (${from})`)
    console.error('соберите: cargo build --release в apps/desktop-rs и apps/shell-ext')
    process.exit(1)
  }
  await copyFile(src, join(out, to))
}

/*
  Значки для пакета.

  Windows требует их даже у пакета, который ничего не показывает: манифест без
  логотипов не проходит проверку при регистрации. Берём тот же фирменный знак,
  что и везде, — второй нарисованный руками разошёлся бы с первым.
*/
const svg = await readFile(join(root, 'apps/dashboard/public/icon.svg'))
const LOGOS = [
  ['Square44x44Logo.png', 44],
  ['Square150x150Logo.png', 150],
  ['StoreLogo.png', 50],
]
for (const [name, size] of LOGOS) {
  const png = await sharp(svg, { density: 384 }).resize(size, size).png().toBuffer()
  await writeFile(join(out, 'Assets', name), png)
}

await copyFile(join(root, 'packaging/msix/AppxManifest.xml'), join(out, 'AppxManifest.xml'))

console.log('раскладка собрана:', out)
console.log('')
console.log('дальше — одна команда от администратора:')
console.log(`  Add-AppxPackage -Register "${join(out, 'AppxManifest.xml')}" -ExternalLocation "${out}"`)
