//! Как выглядит установщик.
//!
//! Тем же языком, что и сам продукт: те же цвета, та же типографика, те же
//! скруглённые кнопки. Установщик — первое, что человек видит от программы, и
//! серое окно из девяностых обещает ровно такую же программу.
//!
//! Один экран, а не мастер из пяти шагов. Ставить нечего выбирать: путь один,
//! компонентов нет, «полная или выборочная» — вопрос, придуманный установщиками
//! для самих себя. Осталось три галочки, и все три про то, что произойдёт
//! **после** установки.

pub const PAGE: &str = r##"<!doctype html>
<html lang="ru"><head><meta charset="utf-8">
<style>
  :root {
    --bg: #0c0f14;
    --card: #141922;
    --line: #1f2836;
    --text: #e8eef7;
    --dim: #8a97ab;
    --faint: #5d6a7e;
    --brand: #2e8bff;
    --mint: #34d39a;
    --rose: #ff6b6b;
    --r: 12px;
  }
  * { box-sizing: border-box; }
  html, body { height: 100%; margin: 0; }
  body {
    display: flex; flex-direction: column;
    background: var(--bg); color: var(--text);
    font: 14px/1.5 "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif;
    user-select: none; overflow: hidden;
  }

  /* Полоса, за которую таскают окно: рамки у него нет. */
  .bar {
    flex: none; display: flex; align-items: center; gap: 10px;
    padding: 12px 12px 12px 18px; -webkit-app-region: drag;
  }
  .bar b { font-size: 13.5px; font-weight: 600; letter-spacing: .01em; }
  .bar .x {
    margin-left: auto; -webkit-app-region: no-drag;
    width: 32px; height: 32px; display: grid; place-items: center;
    border: 0; background: transparent; color: var(--dim);
    border-radius: 8px; cursor: pointer; font-size: 16px;
  }
  .bar .x:hover { background: var(--line); color: var(--text); }

  main { flex: 1; min-height: 0; overflow-y: auto; padding: 6px 28px 0; }

  .hero { display: flex; align-items: center; gap: 16px; margin-bottom: 22px; }
  .hero img { width: 56px; height: 56px; }
  .hero h1 { margin: 0; font-size: 22px; font-weight: 800; letter-spacing: -.02em; }
  .hero p { margin: 3px 0 0; color: var(--dim); font-size: 13px; }

  .facts { display: flex; gap: 8px; margin-bottom: 20px; flex-wrap: wrap; }
  .fact {
    padding: 5px 11px; border-radius: 999px;
    background: var(--card); border: 1px solid var(--line);
    font-size: 12px; color: var(--dim);
  }
  .fact b { color: var(--text); font-weight: 600; }

  label.opt {
    display: flex; gap: 12px; align-items: flex-start;
    padding: 12px 14px; border-radius: var(--r);
    border: 1px solid transparent; cursor: pointer;
  }
  label.opt:hover { background: var(--card); }
  label.opt input { margin: 2px 0 0; accent-color: var(--brand); width: 17px; height: 17px; }
  .opt-title { font-size: 13.5px; font-weight: 600; }
  .opt-why { color: var(--faint); font-size: 12px; margin-top: 2px; }

  footer {
    flex: none; display: flex; align-items: center; gap: 12px;
    padding: 16px 28px 20px;
  }
  .where { color: var(--faint); font-size: 11.5px; min-width: 0; overflow: hidden;
           text-overflow: ellipsis; white-space: nowrap; }
  button.go {
    margin-left: auto; -webkit-app-region: no-drag;
    padding: 11px 26px; border: 0; border-radius: 999px;
    background: var(--brand); color: #fff;
    font: inherit; font-size: 14px; font-weight: 600; cursor: pointer;
  }
  button.go:hover { filter: brightness(1.08); }
  button.go[disabled] { opacity: .5; cursor: default; filter: none; }
  button.ghost { background: transparent; color: var(--dim); border: 1px solid var(--line); }

  /* ---- ход установки ---- */
  ol.steps { list-style: none; margin: 0; padding: 0; display: grid; gap: 2px; }
  ol.steps li {
    display: flex; align-items: center; gap: 11px;
    padding: 9px 12px; border-radius: 10px; font-size: 13.5px; color: var(--faint);
  }
  ol.steps li .dot {
    width: 20px; height: 20px; flex: none; border-radius: 50%;
    border: 2px solid var(--line); display: grid; place-items: center;
    font-size: 12px; color: transparent;
  }
  ol.steps li.now { color: var(--text); background: var(--card); }
  ol.steps li.now .dot { border-color: var(--brand); border-right-color: transparent;
                          animation: spin .8s linear infinite; }
  ol.steps li.done { color: var(--dim); }
  ol.steps li.done .dot { border-color: var(--mint); background: var(--mint); color: #06231a; }
  ol.steps li.skip .dot { border-style: dashed; }
  ol.steps li.bad { color: var(--rose); }
  ol.steps li.bad .dot { border-color: var(--rose); background: var(--rose); color: #2a0b0b; }
  @keyframes spin { to { transform: rotate(360deg); } }

  .note { color: var(--faint); font-size: 12px; margin-top: 16px; }
  .bad-note { color: var(--rose); font-size: 12.5px; margin-top: 14px; }
</style></head>
<body>
  <div class="bar">
    <b>Установка CudBox</b>
    <button class="x" onclick="window.cuddriveWindow.close()">✕</button>
  </div>

  <main>
    <section id="ask">
      <div class="hero">
        <img src="ICON_DATA" alt="">
        <div>
          <h1>CudBox</h1>
          <p>Облако, которое Windows считает диском</p>
        </div>
      </div>

      <div class="facts">
        <span class="fact">Размер: <b id="size">—</b></span>
        <span class="fact">Без прав администратора</span>
        <span class="fact">Только для вас</span>
      </div>

      <label class="opt">
        <input type="checkbox" id="autostart" checked>
        <span>
          <span class="opt-title">Запускать при входе в систему</span>
          <div class="opt-why">Без этого копирование папок начнётся только когда вы сами
            откроете программу. Она живёт в трее и почти ничего не тратит.</div>
        </span>
      </label>

      <label class="opt">
        <input type="checkbox" id="menu" checked>
        <span>
          <span class="opt-title">Пункт в меню проводника</span>
          <div class="opt-why">Правая кнопка по файлу — «В облако», «Переслать ссылкой»,
            «Синхронизировать». Один раз спросит права администратора: наша подпись своя,
            и системе нужно ей поверить. Откажетесь — пункт всё равно будет,
            в «Показать дополнительные параметры».</div>
        </span>
      </label>

      <label class="opt">
        <input type="checkbox" id="desktop">
        <span>
          <span class="opt-title">Ярлык на рабочем столе</span>
          <div class="opt-why">В меню «Пуск» он появится в любом случае.</div>
        </span>
      </label>
    </section>

    <section id="doing" hidden>
      <ol class="steps" id="steps"></ol>
      <p class="note" id="note"></p>
      <p class="bad-note" id="bad" hidden></p>
    </section>
  </main>

  <footer>
    <span class="where" id="where"></span>
    <button class="go" id="go">Установить</button>
  </footer>

<script>
  const STEPS = [
    ['files', 'Кладём файлы'],
    ['links', 'Ярлыки'],
    ['auto',  'Автозапуск'],
    ['list',  'Список программ'],
    ['menu',  'Меню проводника'],
  ]

  const $ = (id) => document.getElementById(id)
  let done = false

  function draw(state) {
    $('steps').innerHTML = STEPS.map(([id, label]) => {
      const s = state[id] || ''
      return `<li class="${s}"><span class="dot">✓</span>${label}${
        s === 'skip' ? ' <span style="margin-left:auto;font-size:12px">пропущено</span>' : ''
      }</li>`
    }).join('')
  }

  window.setup = {
    // Программа зовёт это по ходу дела: один вызов — одно изменение на экране.
    step(state, note) {
      $('ask').hidden = true
      $('doing').hidden = false
      draw(state)
      if (note) $('note').textContent = note
    },
    fail(text) {
      $('bad').hidden = false
      $('bad').textContent = text
    },
    ready(text) {
      done = true
      $('note').textContent = text
      const go = $('go')
      go.disabled = false
      go.textContent = 'Открыть CudBox'
      go.onclick = () => window.cuddrive.call('launch')
    },
    where(path, size) {
      $('where').textContent = path
      $('size').textContent = size
    },
  }

  $('go').onclick = () => {
    $('go').disabled = true
    $('go').textContent = 'Ставим…'
    window.cuddrive.call('install', {
      autostart: $('autostart').checked,
      menu: $('menu').checked,
      desktop: $('desktop').checked,
    })
  }
</script>
</body></html>
"##;

/// Мост между окном и программой.
///
/// Крошечный: установщику нужно два глагола и один способ показать ход. Всё,
/// что сложнее, здесь было бы лишним — окно живёт минуту.
pub const BRIDGE: &str = r#"
(() => {
  const send = (what) => window.ipc && window.ipc.postMessage(what)
  window.cuddriveWindow = { close: () => send('close') }
  window.cuddrive = {
    call: (cmd, args) => send(JSON.stringify({ cmd, args: args ?? null })),
  }
})()
"#;
