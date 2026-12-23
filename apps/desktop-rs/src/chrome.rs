/// Что программа кладёт в страницу до того, как та начнёт работать.
///
/// Здесь две разные вещи, и их полезно не путать. Первая — окно: три глагола,
/// которыми владеет система (свернуть, развернуть, закрыть), и перетаскивание.
/// Вторая — то, ради чего программа вообще нужна: доступ к компьютеру. Диски,
/// каталоги, системные окна выбора файлов, проводник, вход через настоящий
/// браузер. Ничего из этого странице недоступно, и ничем, кроме программы, эту
/// стену не пробить.
///
/// Разметку окна по-прежнему рисует сервис, а не Rust: интерфейс, написанный
/// здесь строковым литералом, стал бы второй системой оформления, которая
/// расходится с настоящей при каждом изменении, о котором никто не вспомнил
/// дважды.
pub const BOOTSTRAP: &str = r#"
(() => {
  // Сервис по этому признаку переключается из веб-страницы в программу: свои
  // кнопки окна, «Мой компьютер» в рельсе, другие имена у действий.
  window.__CUDBOX_DESKTOP__ = { version: 2, platform: 'windows' }
  window.__CUDDRIVE_DESKTOP__ = window.__CUDBOX_DESKTOP__ // old dashboard builds

  const send = (what) => window.ipc && window.ipc.postMessage(what)
  window.cuddriveWindow = {
    minimize: () => send('minimize'),
    toggleMaximize: () => send('maximize'),
    close: () => send('close'),
    startDrag: () => send('drag'),
  }

  /*
    Пары «запрос-ответ» поверх односторонней трубы.

    Мост умеет только слать строки, а нужны ответы: «какие есть диски», «что
    лежит в этой папке», «какие файлы человек выбрал». Поэтому у каждого вызова
    свой номер, страница ждёт обещание, а Rust возвращает результат по тому же
    номеру. Односторонние команды окна оставлены как были — у них нет ответа, и
    заворачивать их в тот же механизм значит усложнять ради единообразия.
  */
  let seq = 0
  const waiting = new Map()

  window.__cuddriveReply = (id, ok, payload) => {
    const slot = waiting.get(id)
    if (!slot) return
    waiting.delete(id)
    ok ? slot.resolve(payload) : slot.reject(new Error(String(payload)))
  }

  const call = (cmd, args) =>
    new Promise((resolve, reject) => {
      const id = ++seq
      waiting.set(id, { resolve, reject })
      send(JSON.stringify({ id, cmd, args: args ?? null }))
      // Ответ, который не пришёл, хуже ошибки: обещание висит вечно, и экран,
      // который его ждёт, остаётся в загрузке навсегда.
      setTimeout(() => {
        if (!waiting.has(id)) return
        waiting.delete(id)
        reject(new Error('Программа не ответила'))
      }, 120000)
    })

  /*
    То, чего нет и не может быть у вкладки браузера.

    Каждое имя названо со стороны человека, а не со стороны системы: не
    `showOpenFilePicker`, а «выбрать файлы»; не `readdir`, а «что в папке».
    Страница разговаривает с программой теми же словами, которыми потом
    напишет их на кнопке.
  */
  window.cuddrive = {
    call,
    /** Версия, платформа — чтобы страница могла честно сказать, где она. */
    info: () => call('app.info'),
    /** Системное окно выбора. Возвращает пути, а не содержимое. */
    pickFiles: () => call('pick.files'),
    pickFolder: () => call('pick.folder'),
    /** Диски и привычные папки — то, с чего начинают в проводнике. */
    drives: () => call('fs.drives'),
    places: () => call('fs.places'),
    /** Что лежит в папке. Папки первыми, как в проводнике. */
    list: (path) => call('fs.list', { path }),
    /** Прочитать файл целиком — для отправки в облако. */
    read: (path) => call('fs.read', { path }),
    /** Показать в проводнике — выделенным, а не открыть. */
    reveal: (path) => call('fs.reveal', { path }),
    /** Отдать ссылку системному браузеру. */
    open: (url) => call('open.external', { url }),
    /** Вход через браузер. Обещание разрешится пропуском, когда человек вернётся. */
    signIn: (base) => call('auth.begin', { base }),
    /** Передумать: перестать ждать браузер и закрыть слушателя. */
    cancelSignIn: () => call('auth.cancel'),

    /**
      Отдать программе пропуск.

      Без него фонового копирования не существует: страница закрыта, а
      отправлять всё равно надо. Второй способ входа заводить нельзя — тогда
      на вопрос «кто вошёл» появятся два ответа, и однажды они разойдутся.
    */
    remember: (token, api, email) => call('app.remember', { token, api, email }),
    forget: () => call('app.forget'),

    /* ------------------------------------------------------ синхронизация -- */
    //
    // Всё возвращает состояние движка целиком. Страница, получающая после
    // каждого действия новую правду, не может разойтись с программой; ответы
    // вида «готово» заставили бы её достраивать состояние самой.
    syncStatus: () => call('sync.status'),
    syncEnable: (enabled) => call('sync.enable', { enabled }),
    /**
      Системное окно выбора папки. Только выбор — в список не кладёт.

      Дальше страница спрашивает, куда папка поедет: в какое пространство и в
      какую папку облака. Раньше папка попадала в список сразу и начинала
      копироваться в личный диск ещё до того, как человек успел сказать, что
      копия нужна команде.
    */
    syncPick: () => call('sync.pick'),
    syncAdd: (path, label, target, workspace) =>
      call('sync.add', { path, label, target, workspace }),
    syncToggle: (path, enabled) => call('sync.toggle', { path, enabled }),
    syncRemove: (path) => call('sync.remove', { path }),
    syncRescan: () => call('sync.rescan'),

    /* --------------------------------------------------------- поручения -- */
    /*
      Отправка, которая переживает окно.

      Возвращает номер, а не ждёт конца. В этом весь смысл: папку на десять
      гигабайт человек не должен сторожить в окошке размером с открытку. Пока
      окно открыто, оно может спрашивать `errandStatus` и показывать полосу;
      закрылось — программа доделает сама и скажет карточкой в углу.
    */
    errandStart: (wish) => call('errand.start', wish),
    /** Без номера — всё, что сейчас в работе. */
    errandStatus: (id) => call('errand.status', id == null ? {} : { id }),

    /* ---------------------------------------------------------- песочница -- */
    /** Готова ли машина: компонент, виртуализация, редакция Windows. */
    sandboxReady: () => call('sandbox.ready'),
    /** Запустить файл в одноразовой машине. */
    sandboxRun: (wish) => call('sandbox.run', wish),

    /* --------------------------------------------------------- диск Z ----- */
    driveStatus: () => call('drive.status'),
    /** Скачать помощника, который переводит облако в диск. */
    driveFetch: () => call('drive.fetch'),
    driveSave: (cfg) => call('drive.save', cfg),
    driveMount: () => call('drive.mount'),
    driveUnmount: () => call('drive.unmount'),

    /* ------------------------------------------------------- проводник ---- */
    shellState: () => call('shell.state'),
    shellSet: (enabled) => call('shell.set', { enabled }),
  }

  /*
    Перетаскивание окна отдаётся системе, а не считается по смещениям мыши.

    `-webkit-app-region: drag` — очевидный ответ, но в WebView2 он вместе с
    полосой съедает нажатия по всему, что на ней лежит, включая сами кнопки
    окна. Просьба к системе взять перетаскивание на себя оставляет кнопки
    живыми и бесплатно даёт прилипание к краям, несколько мониторов и разные
    масштабы на них.
  */
  addEventListener('mousedown', (e) => {
    if (e.button !== 0) return
    const bar = e.target instanceof Element && e.target.closest('[data-app-drag]')
    if (!bar) return
    if (e.target instanceof Element && e.target.closest('button, a, input, select')) return
    send('drag')
  })

  addEventListener('dblclick', (e) => {
    const bar = e.target instanceof Element && e.target.closest('[data-app-drag]')
    if (bar) send('maximize')
  })

  // У окна без рамки нет системного меню, а из оставшихся сочетаний браузера
  // часть программе не подходит вовсе: перезагружать сервис самому себе не
  // нужно, а поиск по странице — это про читалку документов.
  addEventListener('keydown', (e) => {
    const block = (e.ctrlKey && ['f', 'p', 'g', 'j', 'u'].includes(e.key.toLowerCase()))
      || e.key === 'F3'
      || (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === 'i')
    if (block) e.preventDefault()
  })

  // Меню по правой кнопке с пунктами «Назад» и «Исходный код страницы» — то
  // единственное, что выдаёт в окне браузер. Своё меню сервис рисует сам.
  addEventListener('contextmenu', (e) => {
    if (e.target instanceof Element && e.target.closest('input, textarea, [contenteditable="true"]')) return
    e.preventDefault()
  })
})()
"#;
