//! Пункт CudBox в верхнем меню проводника Windows 11.
//!
//! # Зачем отдельная библиотека
//!
//! У меню проводника в Windows 11 два этажа, и читают они разные вещи. Нижний —
//! «Показать дополнительные параметры» — читает реестр, как читал его Windows
//! XP; туда мы уже записаны, и там нас никто не ищет. Верхний, короткий, с
//! крупными значками, читает **только** COM-обработчики `IExplorerCommand`,
//! объявленные в пакете приложения. Другого способа туда попасть нет: ни ключа
//! реестра, ни настройки, ни обходного пути.
//!
//! COM-обработчик — это библиотека, которую проводник грузит **внутрь себя**.
//! Отсюда все ограничения этого файла и главное правило: здесь нельзя думать
//! долго и нельзя ходить в сеть. Меню рисуется в том же потоке, в котором
//! проводник отвечает на мышь, и лишние двести миллисекунд тут — это подвисший
//! на четверть секунды рабочий стол у каждого, кто нажал правую кнопку.
//!
//! Поэтому библиотека умеет ровно две вещи: нарисовать три пункта и запустить
//! программу с путём. Всё остальное — в самой программе, где можно и подумать,
//! и подождать сеть.
//!
//! # Почему без покупки сертификата
//!
//! Пакет с таким обработчиком нужно зарегистрировать в системе. Обычно его
//! подписывают купленным сертификатом, но при включённом режиме разработчика
//! Windows регистрирует и неподписанный. Для своей машины и для тех, кто готов
//! этот режим включить, этого достаточно; для магазина понадобится подпись, и
//! это отдельный разговор.

#![allow(non_snake_case)]

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;

use windows::core::{implement, Interface, Result, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, E_POINTER, S_OK};
use windows::Win32::System::Com::{IBindCtx, IClassFactory, IClassFactory_Impl};
use windows::Win32::UI::Shell::{
    IEnumExplorerCommand, IEnumExplorerCommand_Impl, IExplorerCommand, IExplorerCommand_Impl,
    IShellItemArray, ShellExecuteExW, SHStrDupW, ECF_DEFAULT, ECF_HASSUBCOMMANDS, ECS_ENABLED,
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Кто мы для системы.
///
/// Постоянный на всю жизнь продукта: этот номер записан в манифесте пакета, и
/// смена его означает, что старая регистрация останется висеть, а новая не
/// свяжется ни с чем.
const CLSID_CUDDRIVE: GUID = GUID::from_u128(0x7b1c9a40_5e83_4c17_9f2d_6a4e0d3b8c11);

/// Что предлагаем: название, глагол и номер значка.
///
/// Номера значков — это ресурсы внутри библиотеки, список которых пишет
/// `scripts/build-menu-icons.mjs`. Разойтись им нельзя: расхождение даёт не
/// ошибку, а молча пустой значок.
///
/// Каждому пункту свой знак, а не логотип на всех четырёх. Логотип отвечает на
/// вопрос «чьё это меню», а человек в этот момент спрашивает другое — «что
/// делает вот эта строка».
///
/// «В облако» и «Переслать ссылкой» — разные действия, и оба нужны. Первое
/// просто кладёт файл к себе; второе делает то же самое и вдобавок выдаёт
/// ссылку, которую можно отдать человеку без аккаунта. Объединять их в одно
/// значило бы либо каждый раз плодить ссылки, либо каждый раз ходить за ними
/// отдельно.
const ITEMS: [(&str, &str, u16, bool); 4] = [
    ("В облако", "upload", 2, true),
    ("Переслать ссылкой", "send", 3, true),
    ("Синхронизировать с облаком", "sync", 4, true),
    // Папку не запускают — этот пункт только для файлов.
    ("Запустить в песочнице", "sandbox", 5, false),
];

/* ------------------------------------------------------------- корень ----- */

/// Пункт «CudBox», у которого внутри три других.
#[implement(IExplorerCommand)]
struct Root;

impl IExplorerCommand_Impl for Root_Impl {
    fn GetTitle(&self, _items: windows_core::Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        dup("CudBox")
    }

    fn GetIcon(&self, _items: windows_core::Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        // Единица — знак самого CudBox: у корневого пункта вопрос как раз
        // «чьё это меню».
        icon(1)
    }

    fn GetToolTip(&self, _items: windows_core::Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        // Всплывающих подсказок в этом меню нет вовсе — система их не
        // показывает, и возвращать что-то значит врать самому себе.
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        Ok(GUID::zeroed())
    }

    fn GetState(
        &self,
        _items: windows_core::Ref<'_, IShellItemArray>,
        _slow: windows_core::BOOL,
    ) -> Result<u32> {
        Ok(ECS_ENABLED.0 as u32)
    }

    fn Invoke(
        &self,
        _items: windows_core::Ref<'_, IShellItemArray>,
        _ctx: windows_core::Ref<'_, IBindCtx>,
    ) -> Result<()> {
        // По самому «CudBox» не нажимают — он раскрывается. Но метод обязан
        // существовать, и молчаливое согласие здесь правильнее ошибки.
        Ok(())
    }

    fn GetFlags(&self) -> Result<u32> {
        Ok(ECF_HASSUBCOMMANDS.0 as u32)
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        Ok(Sub::new().into())
    }
}

/* ------------------------------------------------------------ подпункт ---- */

/// Один глагол: как называется, что запускает и каким знаком помечен.
#[implement(IExplorerCommand)]
struct Leaf {
    title: &'static str,
    verb: &'static str,
    icon: u16,
}

impl IExplorerCommand_Impl for Leaf_Impl {
    fn GetTitle(&self, _items: windows_core::Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        dup(self.title)
    }

    fn GetIcon(&self, _items: windows_core::Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        icon(self.icon)
    }

    fn GetToolTip(&self, _items: windows_core::Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        Ok(GUID::zeroed())
    }

    fn GetState(
        &self,
        items: windows_core::Ref<'_, IShellItemArray>,
        _slow: windows_core::BOOL,
    ) -> Result<u32> {
        /*
          «Запустить в песочнице» прячем у папок.

          Папку не запускают, и пункт, который для половины выделенного не
          значит ничего, — это пункт, о который спотыкаются. Проверка дешёвая:
          у нас уже есть путь, а решает расширение.
        */
        if self.verb == "sandbox" {
            let ok = first_path(items.as_ref())
                .map(|p| {
                    let low = p.to_lowercase();
                    low.ends_with(".exe") || low.ends_with(".msi") || low.ends_with(".bat")
                        || low.ends_with(".cmd") || low.ends_with(".ps1") || low.ends_with(".scr")
                })
                .unwrap_or(false);
            if !ok {
                // ECS_HIDDEN
                return Ok(2);
            }
        }
        Ok(ECS_ENABLED.0 as u32)
    }

    fn Invoke(
        &self,
        items: windows_core::Ref<'_, IShellItemArray>,
        _ctx: windows_core::Ref<'_, IBindCtx>,
    ) -> Result<()> {
        let path = match first_path(items.as_ref()) {
            Some(p) => p,
            None => {
                log(&format!("{}: не достали путь из выделения", self.verb));
                return Err(E_FAIL.into());
            }
        };
        let exe = match exe_path() {
            Some(e) => e,
            None => {
                log(&format!("{}: не нашли cudbox.exe ни рядом с собой, ни в реестре", self.verb));
                return Err(E_FAIL.into());
            }
        };

        /*
          Запускаем и сразу отпускаем.

          Ждать здесь нельзя ни секунды: мы внутри проводника, и всё, что
          подвисло тут, подвисло у человека на рабочем столе. Программа сама
          разберётся — она уже запущена и знает, что делать с этим глаголом.
        */
        /*
          Запускаем через оболочку, а не через `CreateProcess`.

          `std::process::Command` — это `CreateProcess`, и из упакованного
          посредника он ведёт себя не так, как из обычной программы: дочерний
          процесс наследует удостоверение пакета со всеми его ограничениями, и
          запуск обычного `.exe` снаружи пакета молча не удаётся. Ошибка при
          этом не возвращается — просто ничего не происходит, ровно то, на что
          человек и пожаловался.

          `ShellExecuteExW` просит запустить оболочку, и та делает это от имени
          человека, а не от имени пакета. Так поступают все расширения
          проводника, и по той же самой причине.
        */
        let file: Vec<u16> = exe.encode_utf16().chain(std::iter::once(0)).collect();
        let args: Vec<u16> = format!("--{} \"{}\"", self.verb, path)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        let mut info = SHELLEXECUTEINFOW {
            cbSize: core::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(args.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };

        match unsafe { ShellExecuteExW(&mut info) } {
            Ok(()) => Ok(()),
            Err(e) => {
                log(&format!("{}: не запустилось «{exe}»: {e}", self.verb));
                Err(E_FAIL.into())
            }
        }
    }

    fn GetFlags(&self) -> Result<u32> {
        Ok(ECF_DEFAULT.0 as u32)
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        Err(E_NOTIMPL.into())
    }
}

/* --------------------------------------------------------- перечисление --- */

#[implement(IEnumExplorerCommand)]
struct Sub {
    at: std::cell::Cell<usize>,
}

impl Sub {
    fn new() -> Self {
        Sub {
            at: std::cell::Cell::new(0),
        }
    }
}

impl IEnumExplorerCommand_Impl for Sub_Impl {
    fn Next(
        &self,
        want: u32,
        out: *mut Option<IExplorerCommand>,
        got: *mut u32,
    ) -> HRESULT {
        if out.is_null() {
            return E_POINTER;
        }
        let mut made = 0u32;
        for slot in 0..want as usize {
            let at = self.at.get();
            if at >= ITEMS.len() {
                break;
            }
            self.at.set(at + 1);
            let (title, verb, icon, _) = ITEMS[at];
            let leaf: IExplorerCommand = Leaf { title, verb, icon }.into();
            unsafe { *out.add(slot) = Some(leaf) };
            made += 1;
        }
        if !got.is_null() {
            unsafe { *got = made };
        }
        if made == want {
            S_OK
        } else {
            // S_FALSE — «отдал меньше, чем просили». Не ошибка: так
            // перечисление сообщает, что дошло до конца.
            HRESULT(1)
        }
    }

    fn Skip(&self, count: u32) -> Result<()> {
        self.at.set((self.at.get() + count as usize).min(ITEMS.len()));
        Ok(())
    }

    fn Reset(&self) -> Result<()> {
        self.at.set(0);
        Ok(())
    }

    fn Clone(&self) -> Result<IEnumExplorerCommand> {
        let copy = Sub::new();
        copy.at.set(self.at.get());
        Ok(copy.into())
    }
}

/* ------------------------------------------------------------- фабрика ---- */

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: windows_core::Ref<'_, windows::core::IUnknown>,
        iid: *const GUID,
        object: *mut *mut core::ffi::c_void,
    ) -> Result<()> {
        if outer.is_some() {
            return Err(windows::Win32::Foundation::CLASS_E_NOAGGREGATION.into());
        }
        let root: IExplorerCommand = Root.into();
        unsafe { root.query(iid, object).ok() }
    }

    fn LockServer(&self, _lock: windows_core::BOOL) -> Result<()> {
        Ok(())
    }
}

/* ------------------------------------------------------------ экспорт ----- */

/// То, ради чего библиотека вообще существует: отдать проводнику фабрику.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    class: *const GUID,
    iid: *const GUID,
    object: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if class.is_null() || iid.is_null() || object.is_null() {
        return E_POINTER;
    }
    if *class != CLSID_CUDDRIVE {
        return windows::Win32::Foundation::CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = Factory.into();
    factory.query(iid, object)
}

/// Проводник спрашивает, можно ли нас выгрузить. Всегда можно: состояния,
/// которое стоило бы беречь между вызовами, у нас нет.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_OK
}

/* ------------------------------------------------------------ мелочёвка --- */

/// Строка для проводника — в его памяти, а не в нашей.
///
/// Освобождать её будет он, и своим `CoTaskMemFree`; отдать сюда указатель на
/// нашу строку значит подсунуть ему чужую память на освобождение.
fn dup(text: &str) -> Result<PWSTR> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { SHStrDupW(PCWSTR(wide.as_ptr())) }
}

/// Записка о том, что не получилось.
///
/// Библиотека работает внутри чужого процесса: ни консоли, ни отладчика, ни
/// возможности что-то напечатать. Когда «ничего не происходит», единственный
/// способ узнать почему — попросить её саму рассказать. Ровно этим и нашлась
/// причина: программа не находилась в реестре, потому что у упакованного
/// процесса он перенаправлен.
///
/// Пишем **только неудачи**. Строка на каждое удачное нажатие — это запись на
/// диск из недр проводника по десять раз на дню и файл, который никто никогда
/// не прочтёт.
///
/// И искать её надо не там, где ожидаешь: у пакета своя папка данных, так что
/// путь получается вида
/// `AppData\Local\Packages\CudDrive.ShellMenu_…\LocalCache\Local\CudDrive`.
fn log(line: &str) {
    use std::io::Write;
    let Some(dir) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let path = std::path::Path::new(&dir).join("CudBox").join("shell.log");
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}

/// Знак для меню.
///
/// Две вещи здесь сделаны нарочно, и обе — из-за того, что новое меню Windows 11
/// капризнее старого.
///
/// **Номер ресурса отрицательный.** `путь,0` означает «нулевая по счёту иконка»
/// и работает в старом меню; новое понимает только `путь,-N`, где N — настоящий
/// номер ресурса. С положительным значок просто не появляется, и никакой ошибки
/// при этом нет — молча пусто.
///
/// **Путь — до самой библиотеки, а не до программы.** Раньше он читался из
/// реестра, и это была лишняя связь: реестр мог не успеть заполниться, а
/// программу могли перенести. Знак, лежащий внутри библиотеки, есть всегда —
/// ровно тогда, когда её грузят.
fn icon(resource: u16) -> Result<PWSTR> {
    match self_path() {
        Some(dll) => dup(&format!("{dll},-{resource}")),
        None => Err(E_NOTIMPL.into()),
    }
}

/// Где лежит сама эта библиотека.
///
/// Спрашиваем систему по адресу внутри себя: `GetModuleFileNameW` от `NULL`
/// вернул бы путь проводника, а он нам не нужен.
fn self_path() -> Option<String> {
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::{
        GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
        GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    };

    let mut me = HMODULE::default();
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(self_path as *const () as *const u16),
            &mut me,
        )
        .ok()?;

        let mut buf = [0u16; 1024];
        let len = GetModuleFileNameW(Some(me), &mut buf);
        if len == 0 {
            return None;
        }
        Some(OsString::from_wide(&buf[..len as usize]).to_string_lossy().to_string())
    }
}

/// Где лежит программа.
///
/// Сначала — сосед по папке, и это главный путь.
///
/// Реестр был первым решением и оказался неверным: библиотека работает внутри
/// **упакованного** посредника, а у пакета и реестр, и папка данных
/// перенаправлены в его собственные. Он честно читал `HKCU\Software\CudDrive`
/// и честно ничего там не находил — то, что записала обычная программа, ему
/// просто не видно. Снаружи это выглядело как «пункт есть, а не работает».
///
/// Сосед по папке от перенаправления не зависит: раскладку собирает один
/// скрипт, и он кладёт программу и библиотеку рядом. Реестр остался запасным
/// путём — на случай, когда библиотеку положили отдельно.
///
/// Старые имена тоже проверяются, и по той же причине, по которой запасным
/// оставлен реестр: библиотеку и программу кладут рядом при сборке пакета, и
/// машина, обновлённая поверх старой установки, какое-то время несёт старую
/// разводку. Имя `cuddrive.exe` там уже новое — но `ExePath` в реестре может
/// ещё указывать на путь, записанный прошлой версией.
fn exe_path() -> Option<String> {
    if let Some(dll) = self_path() {
        for name in ["cudbox.exe", "cuddrive.exe", "cloudmi.exe"] {
            let near = std::path::Path::new(&dll).with_file_name(name);
            if near.exists() {
                return Some(near.to_string_lossy().to_string());
            }
        }
    }
    exe_from_registry()
}

fn exe_from_registry() -> Option<String> {
    let value: Vec<u16> = "ExePath\0".encode_utf16().collect();

    // Оба ключа: новый пишет текущая версия, старый остался у машин, что
    // обновились поверх прошлой. Значение одно и то же, стоит проверить оба.
    for key in ["Software\\CudBox\0", "Software\\CudDrive\0", "Software\\CloudMi\0"] {
        let name: Vec<u16> = key.encode_utf16().collect();
        let mut buf = [0u16; 1024];
        let mut size = (buf.len() * 2) as u32;
        if let Some(found) = read_exe_path(&name, &value, &mut buf, &mut size) {
            return Some(found);
        }
    }
    None
}

fn read_exe_path(
    name: &[u16],
    value: &[u16],
    buf: &mut [u16],
    size: &mut u32,
) -> Option<String> {
    use windows::Win32::System::Registry::{
        RegCloseKey, RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ,
    };

    unsafe {
        let ok = RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(name.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(size),
        );
        let _ = RegCloseKey;
        if ok.is_err() {
            return None;
        }
    }

    let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
    if len == 0 {
        return None;
    }
    Some(OsString::from_wide(&buf[..len]).to_string_lossy().to_string())
}

/// Путь первого выделенного файла.
///
/// Первого, а не всех: три из трёх наших действий работают с одним объектом, а
/// пачку человек отправляет из самой программы, где её видно списком.
fn first_path(items: Option<&IShellItemArray>) -> Option<String> {
    let items = items?;
    unsafe {
        let item = items.GetItemAt(0).ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let text = raw.to_string().ok()?;
        windows::Win32::System::Com::CoTaskMemFree(Some(raw.0 as *const _));
        Some(text)
    }
}
