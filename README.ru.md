# StepCore

[English](README.md) · **Русский**

![banner](docs/banner.png)

[![tests](https://img.shields.io/badge/tests-132%20rust%20%2B%2025%20demo%20%2B%2072%20conformance-brightgreen)](#тесты-и-доказательства)
[![version](https://img.shields.io/badge/version-0.6.0-blue)](CHANGELOG.md)
[![license](https://img.shields.io/badge/license-MIT-green)](LICENSE)
[![platform](https://img.shields.io/badge/platform-headless%20linux%20%2F%20wasm32-lightgrey)](#что-в-коробке)

StepCore — детерминированная платформа приложений, выросшая из архитектурной карты владельца
«Бюджетируемая платформа step + эффекты» (v0.1, 2026-12-28, см.
[docs/PROVENANCE.md](docs/PROVENANCE.md)):

- приложение — это **ядро** `step(state, input) -> (state', effects)`;
- ядро не трогает ОС: файлы, консоль, время и случайность приходят **данными** (эффектами и
  кадрами входа), хост проверяет их по capability-политике;
- единый переносимый формат модуля (WebAssembly MVP) исполняется на любом тонком хосте;
- реальные Linux C-программы **пересобираются из исходников** против libc-шима, чьи системные
  вызовы — эффекты, и работают на том же рантайме;
- бюджеты времени, памяти и аллокаций **измеряются**, а невыполнение бюджета записывается.

Это работающий срез до этапа 1 карты включительно: ABI 1.0 + headless-хост, интерпретатор
Wasm без зависимостей с приостановкой/возобновлением, C libc-шим, **gfx2d командный буфер**
с программным рендерером и desktop-хостом с окном, **ноль аллокаций хоста на шаг** в
установившемся режиме (0.000 аллокаций/шаг для step-ядер и gfx2d после прогрева — это
доказывает тест со считающим аллокатором) — и шесть приложений: эталонный `hello-step`,
**breakout** (2D-игра) и **mandel** (утилита-просмотрщик множества Мандельброта) на профиле
gfx2d, **kilo** (редактор) и **2048** (игра), пересобранные из оригинальных Linux-исходников,
и **Spout** — настоящая SDL 1.2-игра, пересобранная без правок исходников 2002 года против
SDL 1.2-шима, который превращает `SDL_Flip` в эффекты gfx2d.

## Что в коробке

| часть | где | что делает |
|---|---|---|
| спецификация ABI 1.0 | [docs/ABI.md](docs/ABI.md) | кадры входа, поток эффектов, манифест, трассы, step-core и POSIX-личность |
| `stepcore-abi` | `crates/stepcore-abi` | строгий бинарный кодек, помощники payload, валидатор manifest JSON, трасса, FNV-1a 64 |
| `stepcore-wasm` | `crates/stepcore-wasm` | парсер/валидатор WebAssembly MVP + интерпретатор с **suspend / resume / yield** (стек вызовов — данные) |
| `stepcore-rt` | `crates/stepcore-rt` | машинки процессов (step + POSIX), очередь эффектов (таймаут, отмена, backpressure, порядок), маршрутизация `GfxSink`, capability-политика, виртуальные часы, replay трасс |
| `stepcore-gfx` | `crates/stepcore-gfx` | целочисленный программный рендерер (clear / rect / sprite / text, битмап-шрифт 8x16) + детерминированный PNG-кодек |
| CLI `stepcore` | `crates/stepcore-cli` | headless-хост: `run`, `replay`, `budget`, `demo`, `aot` (wasm → C образ; `--cache DIR` кэш с хэш-метаданными), экранный ANSI-снимок, `--gfx`/`--shot` PNG-снимки, дамп кадров `--shot-every DIR`, нативный движок: автоподхват `dist/aot/<app>.so|.dll` (с проверкой хэша), `--aot LIB`, `--no-aot` |
| `stepcore-window` | `crates/stepcore-window` | desktop-хост с окном (winit 0.30 + softbuffer 0.4 — единственный крейт с внешними зависимостями): тики 60 Гц, клавиатура → `IN_KEY`, презентация кадров |
| C SDK | `sdk/` | step-core SDK, gfx2d SDK, libc-шим + crt0, **SDL 1.2-шим** (`sdk/sdl-shim/`), заголовки |
| приложения | `apps/`, `dist/` | `hello-step`, `breakout`, `mandel` (step cores), `kilo`, `game2048`, `spout` (POSIX, вендоренные исходники без правок) |
| GIF | `docs/gifs/`, `tools/make_gif.py` | анимированные записи, отрендеренные headless-рендерером из реального потока кадров: Spout, breakout, mandel (энкодер на Python без зависимостей) |

Экраны, отрендеренные `stepcore run` из реального байтового потока консоли:

| kilo (пересобран из antirez/kilo) | 2048 (пересобран из mevdschee/2048.c) |
|---|---|
| ![kilo](docs/shots/kilo.png) | ![2048](docs/shots/2048.png) |

Приложения gfx2d (step cores, рендер программного рендерера):

| breakout (игра, headless `--shot`) | mandel (утилита, headless `--shot`) | живое окно (`stepcore-window`, X11) |
|---|---|---|
| ![breakout](docs/shots/breakout.png) | ![mandel](docs/shots/mandel.png) | ![window](docs/shots/breakout-window.png) |

Spout — настоящая SDL 1.2-игра (Kuni, 2002, MIT), пересобранная из неизменённых C-исходников
против SDL 1.2-шима (POSIX + gfx2d), отрендеренная тем же программным рендерером:

| spout, кадр целиком | spout, увеличенное поле |
|---|---|
| ![spout](docs/shots/spout.png) | ![spout zoom](docs/shots/spout-zoom.png) |

Анимированные записи (`docs/gifs/`, собраны `tools/make_gif.py` из `--shot-every DIR`):

| Spout | breakout | mandel |
|---|---|---|
| ![spout gif](docs/gifs/spout.gif) | ![breakout gif](docs/gifs/breakout.gif) | ![mandel gif](docs/gifs/mandel.gif) |

**WordCraft на StepCore** — настоящий движок [WordCraft](https://github.com/storytold/wordcraft)
v0.22.0 (`wordcraft-docx` → `wordcraft-layout` → `vello_cpu`) работает как step-core модуль
(`dist/wordcraft.wasm`, 21 МБ, **ноль импортов**): читает `doc.docx` через `EFF_FS_READ`,
верстает, растеризует страницу и загружает её в gfx2d плитками ≤800 КБ; `n`/`p` листают
страницы. Подробности — [docs/WORDCRAFT.md](docs/WORDCRAFT.md), issue #7.

| WordCraft, страница 1 (1024×768, `--shot`) | страница 2 |
|---|---|
| ![wordcraft](docs/shots/wordcraft.png) | ![wordcraft p2](docs/shots/wordcraft-p2.png) |

## Быстрый старт

Нужны: Rust ≥ 1.75, `clang` с целью wasm32 (`wasm-ld`), `llvm-nm` (проверка импортов/экспортов
в скрипте сборки). Базовые крейты (abi, wasm, rt, cli, gfx) — ноль зависимостей из crates.io;
внешние крейты (`winit`, `softbuffer`) тянет только desktop-хост с окном.

```bash
cargo build --release            # target/release/stepcore + stepcore-window
bash tools/build-apps.sh         # пересборка dist/*.wasm из C-исходников (clang -> wasm32)
./target/release/stepcore demo   # самопроверка end-to-end: ожидается 25/25 checks passed
cargo test --workspace           # 121 Rust-тест
bash tests/conformance.sh ./target/release/stepcore   # 35 проверок conformance
```

### Запуск портированных приложений без экрана

```bash
# 1. hello-step (step core): тики, клавиши, текст, асинхронный FS_WRITE
printf 'tick 16\ntick 16\nkey a\ntype hello\ntick 16\n' > /tmp/hello.script
./target/release/stepcore run dist/hello-step.wasm --script /tmp/hello.script --sandbox /tmp/sb --trace /tmp/hello.sctrace

# 2. kilo: открыть doc.txt, набрать две строки, Ctrl-S (0x13), Ctrl-Q (0x11)
mkdir -p /tmp/kilodemo && printf 'hello\n' > /tmp/kilodemo/doc.txt
printf 'arg doc.txt\ntype "line1\\rline2\\r"\ntype "\\x13"\ntype "\\x11"\n' > /tmp/kilo.script
./target/release/stepcore run dist/kilo.wasm --script /tmp/kilo.script --sandbox /tmp/kilodemo --trace /tmp/kilo.sctrace
cat /tmp/kilodemo/doc.txt        # -> line1 / line2 / hello

# 3. 2048: четыре хода, выход q + y
printf 'type "a"\ntype "d"\ntype "s"\ntype "w"\ntype "q"\ntype "y"\n' > /tmp/g.script
./target/release/stepcore run dist/game2048.wasm --script /tmp/g.script --sandbox /tmp/sb2048

# 4. детерминированный replay записанной трассы (песочница и консоль не нужны)
./target/release/stepcore replay dist/kilo.wasm --trace /tmp/kilo.sctrace --arg doc.txt

# 5. бюджеты
./target/release/stepcore budget dist/hello-step.wasm --script /tmp/hello.script --runs 5

# 6. gfx2d без экрана: программный рендерер + PNG-снимок
printf 'tick 16\nkey space\ntick 16\nkey right\ntick 16\n' > /tmp/breakout.script
./target/release/stepcore run dist/breakout.wasm --gfx --shot /tmp/breakout.png --script /tmp/breakout.script --sandbox /tmp/sb-gfx

# 7. gfx2d в настоящем окне (X11/Wayland); выход — как в приложении
./target/release/stepcore-window dist/breakout.wasm
#    X11 end-to-end (XTEST-клавиши + скриншот окна + чистый выход):
bash scripts/e2e_gfx_window.sh ./target/release/stepcore-window dist/breakout.wasm docs/shots/breakout-window.png

# 8. spout: настоящая SDL 1.2-игра (POSIX + SDL-шим -> gfx2d), headless-снимок и replay
printf 'key enter\nkey a\neof\n' > /tmp/spout.script
./target/release/stepcore run dist/spout.wasm --gfx --shot /tmp/spout.png --script /tmp/spout.script --sandbox /tmp/sb-spout --trace /tmp/spout.sctrace
./target/release/stepcore replay dist/spout.wasm --trace /tmp/spout.sctrace --gfx --shot /tmp/spout-replay.png

# 9. анимированный GIF из дампа кадров (PNG-кадры пишет headless-рендерер)
./target/release/stepcore run dist/breakout.wasm --gfx --shot-every /tmp/br-frames --script /tmp/breakout.script --sandbox /tmp/sb-gif
python tools/make_gif.py /tmp/br-frames /tmp/breakout.gif --scale 2 --fps 12

# 10. нативный AOT: кэш dist/aot + автоподхват (issue #4)
tools/build-aot.sh                         # собирает dist/aot/<app>.so + <image>.aot (свежие пропускает)
tools/build-apps.sh --aot                  # пересобрать приложения и затем AOT-кэш
./target/release/stepcore aot dist/hello-step.wasm --cache dist/aot --check   # проверить без сборки
# run/replay/budget сами подхватывают <каталог wasm>/aot/<app>.<so|dll>, если sidecar .aot
# совпадает с FNV-1a 64 хэшем + длиной wasm и версией транспилятора
./target/release/stepcore run dist/spout.wasm --gfx --shot /tmp/spout.png \
    --script /tmp/spout.script --sandbox /tmp/sb-spout   # "engine":"native" в --json
./target/release/stepcore run dist/spout.wasm --no-aot ... # принудительно интерпретатор (или STEPCORE_AOT=0)
./target/release/stepcore budget dist/kilo.wasm --script /tmp/kilo.script --json  # добавляет "engine"
# явный образ / сборка из исходников
./target/release/stepcore aot dist/spout.wasm --build /tmp/spout-aot
./target/release/stepcore run dist/spout.wasm --aot /tmp/spout-aot.so ...
```

`run --json` печатает машиночитаемую сводку (`exit`, `fault`, `steps`, `effects`, `logs`,
`screen`, `trace_digest`). `--trace FILE` пишет трассу `sctrace`; replay побайтово сверяет
каждый сгенерированный эффект с записью и выходит с ошибкой на первом расхождении (в
`tests/conformance.sh` есть и проверка, что подправленная трасса отвергается).

### Язык сценариев (headless-хост)

| строка | смысл |
|---|---|
| `arg TEXT` | добавить `argv` (POSIX-приложениям, после `argv[0] = manifest.name`) |
| `type TEXT` / `text TEXT` | байты консоли в stdin (POSIX); кадр `IN_TEXT` (step-core) |
| `key NAME` | клавиша: символ или `enter esc tab backspace del up down left right home end pgup pgdn space` |
| `tick MS` | сдвинуть виртуальные часы на `MS` (step-core получает `IN_TICK`) |
| `eof` | конец ввода консоли |
| `pressure low\|medium\|critical` | `IN_BUDGET_PRESSURE` |
| `lifecycle pause\|resume\|terminate\|focus_lost\|focus_gain` | `IN_LIFECYCLE` |

Экранирование в `TEXT`/`NAME`: `\n \r \t \e \xNN \\ \"`; кавычки вокруг строки необязательны.

## Как это устроено

```
apps:  hello-step (step core)                 kilo, game2048, spout (POSIX, пересобраны из C)
             |                                     |            |
sdk:   stepcore_sdk.h + gfx2d/stepcore_gfx.h        libc-shim + crt0   sdl-shim (SDL 1.2)
             |                                       | один импорт: sc.sys(kind, ptr, len) 10..14
ABI:   input_frame / effects_stream / manifest.json / gfx-кадр                (stepcore-abi)
             |                                       |
runtime: step-машина + GfxSink  |  POSIX-машина (приостановка на блокирующих вызовах) (stepcore-rt)
             |                                       |
wasm:  интерпретатор WebAssembly MVP с приостановкой/возобновлением           (stepcore-wasm)
             |                                       |
hosts: headless CLI (run/replay/budget/demo/--gfx/--shot)   (stepcore-cli)
       desktop-хост с окном (winit+softbuffer)              (stepcore-window)
       целочисленный программный рендерер + PNG-кодек       (stepcore-gfx)
```

Две личности на одном ABI (подробности в [docs/ABI.md](docs/ABI.md) и [docs/ARCH.md](docs/ARCH.md)):

1. **step core** — экспортирует `sc_in_buf`, `sc_state_buf`, `step(in_len, state_len) -> result_ptr`.
   Читает `input_frame`, возвращает `effects_stream`. Состояние — непрозрачная строка байт,
   которой владеет хост. Асинхронные эффекты несут монотонный `req_id`; ответы приходят
   кадрами входа `IN_IO_OK` / `IN_IO_ERR` с тем же `req_id`.
2. **POSIX-личность** — исходные Linux C-программы, скомпилированные clang в wasm32 против
   libc-шима. Таблица fd живёт в памяти модуля, все системные вызовы идут через один импорт.
   Блокирующие вызовы (`read(0)`, `sleep`) **приостанавливают** интерпретатор: стек операндов,
   кадры вызовов и счётчик команд — это данные, поэтому рантайм паркует процесс на виртуальных
   часах и позже возобновляет импорт со значением-ответом. Без потоков и без Asyncify.
3. **профиль gfx2d** (`docs/ABI.md §10`) — кадр это один синхронный эффект со списком команд
   (`CLEAR`, `RECT`, `SPRITE`, `TEXT`, `PRESENT`); текстуры загружаются по хэндлу
   (`EFF_GFX_CREATE_TEXTURE`, асинхронно с ответом), удаляются синхронно, размер вьюпорта
   запрашивается (`EFF_GFX_SIZE`). Рантайм строго проверяет кадры (`E-ABI` на битом payload),
   лимиты текстур (`IN_IO_ERR(denied)`) и отдаёт команды в `GfxSink`: headless CLI подключает
   целочисленный программный рендерер и умеет сохранить детерминированный PNG (`--shot`);
   desktop-хост показывает кадр в окне winit. Требование `gfx2d` без sink отвергается с
   `E-PROFILE` (headless: нужен `--gfx`); опциональный `gfx2d` деградирует. Записанная трасса
   воспроизводит те же кадры и **побайтово тот же PNG-снимок** (проверяется demo и conformance).

4. **SDL 1.2-шим поверх gfx2d** (`sdk/sdl-shim/`, POSIX-личность) — настоящие SDL 1.2-игры
   пересобираются без правок: `SDL_SetVideoMode` выделяет 16-битную RGB565-поверхность в
   памяти гостя (`SC_GFX_SIZE`, вид 13 — размер вьюпорта у хоста), `SDL_Flip` конвертирует её
   в RGBA8, загружает текстурой (`SC_GFX_CREATE_TEXTURE`, вид 11, приостанавливает вызов) и
   показывает `CLEAR + SPRITE(весь вьюпорт) + PRESENT` одним `EFF_GFX_FRAME` (`SC_GFX_FRAME`,
   вид 10). `SDL_PollEvent` читает stdin (`SC_POLL_IN`, вид 14 — неблокирующая проверка
   готовности) и превращает байты в SDL-события клавиш; `SDL_Delay`/`SDL_GetTicks` идут по
   виртуальным часам (`SC_SLEEP`, `SC_NOW_US`). Это те же эффекты gfx2d, что у step-ядер:
   POSIX-игры проходят через ту же очередь, рендерер, PNG-снимок и replay трасс. Spout (ниже) —
   доказывающий пример.

5. **Дешёвый fork** (`Runtime::fork` / `commit_from`, ADR 0004) — step-ядро можно форкнуть за
   O(1) по размеру состояния: живое состояние родителя становится неизменяемой общей головой
   (`Arc<[u8]>`), ребёнок получает пустой буфер (`deferred`) и материализует свою копию на
   первом шаге (copy-on-write); разобранный модуль тоже общий (`Arc<Module>`). Commit переносит
   состояние ребёнка в родителя (или делит голову, если ребёнок не шагал); выбросить ребёнка —
   abort. Форкнутые дети изолированы: их шаги, трассы и логи не трогают родителя.

Семантика эффектов реализована и проверена в `crates/stepcore-rt/tests/semantics.rs`:

- **детерминизм / replay** — одинаковые входы → побайтово одинаковая трасса; replay совпадает,
  подправленная трасса отвергается;
- **capability-политика** — пути относительны песочнице и должны попадать в `allow_paths`
  (абсолютные, `..`, NUL и выход по симлинку запрещаются → `IN_IO_ERR(denied)`, не падение);
- **backpressure** — не более 32 неотвеченных асинхронных эффектов; сверх — `IN_IO_ERR(backpressure)`;
- **таймаут** — дедлайн по виртуальным часам (по умолчанию 5000 мс) → `IN_IO_ERR(timeout)`;
- **отмена** — `EFF_CANCEL(req)` всегда отвечает `IN_IO_ERR(cancelled)`, даже для неизвестного req;
- **порядок** — эффекты исполняются в порядке выдачи, ответы несут совпадающий `req_id`;
- **частичный ввод-вывод** — `FS_READ` возвращает фактические байты, ответ `FS_WRITE` — `written: u32`;
- **бюджеты** — модуль обязан объявить максимум памяти в пределах `budget.mem_bytes`;
  отсутствие требуемого профиля у хоста — понятный отказ запуска; трэп гостя — фолт
  `E-TRAP`/`E-ABI`, а не падение хоста;
- **POSIX gfx + replay** — `crates/stepcore-rt/tests/alloc_budget.rs` доказывает, что горячий
  путь в установившемся режиме ничего не аллоцирует (step-ядра, кадры gfx2d, перезагрузка
  текстуры); conformance доказывает, что трасса Spout воспроизводится побайтово (`70/70`
  входов, `137/137` эффектов) и даёт побайтово тот же PNG-снимок.

## Тесты и доказательства

Реальный вывод этого рабочего дерева лежит в [docs/DEMO.txt](docs/DEMO.txt) и
[docs/CONFORMANCE.txt](docs/CONFORMANCE.txt):

- `cargo test --workspace` → **132 passed** (abi 39 вкл. gfx-кодек, wasm 30, rt unit 7, rt
  semantics 12, rt gfx_sink 6, **alloc_budget 4** со считающим глобальным аллокатором,
  **fork 4**, **aot 3** (паритет с интерпретатором; берут готовый `dist/aot` кэш, поэтому
  без C-компилятора при свежем кэше), gfx-рендерер 16, cli 8, **cli aot_cache 3**
  (автоподхват/флаги/replay, устаревшие метаданные и битый образ, пропуск/пересборка кэша));
  фаззинг парсера: 60 000 случайных/мутированных wasm-буферов, wire+JSON: 100 000 буферов,
  PNG-декод на битом вводе — без паник.
- `stepcore demo` → **25/25 проверок**: детерминизм и replay hello-step, правка/сохранение и экран
  kilo, ходы и экран 2048, кадры breakout + проверки пикселей (фон, кирпичи, платформа),
  PNG-roundtrip, **байт-идентичный PNG из replay**, цвета фрактала mandel и replay,
  **spout** (SDL 1.2-игра): запуск + пиксели кадра + совпадение replay трассы.
- `tests/conformance.sh` → **72 passed, 3 failed** (75 проверок): базовые проверки на
  интерпретаторе плюс AOT-раздел — метаданные кэша (`aot --cache --check` up to date для всех
  шести приложений), паритет интерпретатор/нативный движок **для всех шести приложений**
  (тот же digest трассы, нет фолта, PNG побайтово равен, replay на нативном движке MATCH +
  тот же PNG), образ с чужим хэшем не подхватывается, битый образ откатывается с warning,
  `--no-aot` / `STEPCORE_AOT=0`, `budget --aot`, сборка spout из исходников (`aot --build`).
  3 падения — проверки Win98-хоста: `hosts/win98/{build.sh,sc98_host.c,cmp_png_bmp.py}`
  упомянуты в `docs/VM.md` и conformance, но **отсутствуют в репозитории** (issue #1).
  CI на Linux-раннере их пропускает (нет zig) и зелёный.
- `scripts/e2e_gfx_window.sh` на X11 → PASS: живое окно `stepcore-window`, XTEST-клавиши доходят,
  Escape завершает с `exit=Some(0)`, `frames_presented=143–150` за ~2.5 с (~57 fps), снят скриншот
  окна 640x480 (`docs/shots/breakout-window.png`).
- GitHub Actions CI (`.github/workflows/ci.yml`) → fmt-проверка, 132 теста, все шесть
  приложений пересобраны из исходников системным clang (wasm32), release-сборка, demo 25/25,
  conformance на Linux-раннере (72 проверки; 3 проверки Win98-хоста требуют zig и
  отсутствующих исходников `hosts/win98`; X11 e2e окна — только локально).

Измеренные числа (полная таблица и оговорки — в [docs/BUDGETS.md](docs/BUDGETS.md)):

| метрика | измерено |
|---|---|
| размер модуля | hello-step 3 985 Б · breakout 6 908 Б · mandel 6 101 Б · 2048 31 370 Б · kilo 43 262 Б · spout 40 454 Б |
| время шага (release) | hello-step p50 9,1 мкс · breakout p50 27,8 мкс (p99 1,76 мс — загрузка текстуры) · mandel p99 ~180 мс (пересчёт текстуры по клавише) |
| пик памяти гостя | hello-step 1,25 МБ · breakout 512 КБ · mandel 576 КБ · kilo/2048 192 КБ · spout 1,0 МБ (917 КБ) |
| аллокации хоста на шаг | **0,000 в установившемся режиме** для log-only и gfx2d (тесты `alloc_budget`); CLI `budget` hello-step 2,33/шаг (из них 2,0 — `std::fs` на Windows: путь → UTF-16 в `FS_WRITE`-тике, документированное исключение); breakout 1,39/шаг всего, **0,000 steady** |
| аллокации хоста на сценарий | kilo **248** (было 56 365 в 0.2.0) · 2048 **732** (было 185 356) · spout **716** на 137 эффектов |
| темп кадров окна (X11 e2e) | 143–150 кадров за ~2,5 с ≈ 57 fps при 640x480 |
| RSS хоста в бюджетных прогонах | 3,4–5,7 МБ (Linux; на Windows не отчитывается) |

Числа выше перемерены для 0.3.0 на Windows 11 x86_64, release; числа 0.2.0 на Linux и полная
методика — в [docs/BUDGETS.md](docs/BUDGETS.md).

## Честные ограничения

Это работающий срез, а не вся карта. Чего **нет**:

- **Нет хоста Android, хоста PS Vita, gfx3d, аудио, сети, spawn и пакетного репозитория.**
  gfx2d (2D командный буфер, программный рендерер, desktop-хост с окном) реализован; gfx3d
  (бит 2 профиля) и остальные зарезервированные виды эффектов отвечают `IN_IO_ERR(unsupported)`
  / `ENOSYS`. Ничего не додумано молча (открытые решения владельца из §14 карты остаются
  открытыми, см. [docs/adr/0001-mvp-decisions.md](docs/adr/0001-mvp-decisions.md),
  [docs/adr/0002-gfx2d-and-desktop-host.md](docs/adr/0002-gfx2d-and-desktop-host.md)).
- **SDL 1.2-шим — подмножество «видео + клавиатура»** (`sdk/sdl-shim/SDL/SDL.h`): 16-битные
  RGB565-поверхности, `SDL_Flip/UpdateRect/FillRect/BlitSurface/MapRGB/Lock/Unlock`,
  `SDL_PollEvent`/`SDL_GetKeyState`, `SDL_GetTicks`/`SDL_Delay`. Нет аудио-микшера, джойстика,
  CD/потоков/GL/таймер-подсистемы, 8-битных палитр, событий мыши, `SDL_ConvertSurface` и
  масштабирования внутри SDL (презентер растягивает поверхность 320×240 на весь вьюпорт).
  Spout использует только поддерживаемое подмножество и собирается без правок.
- **spout даёт ~8–9 представленных кадров в секунду без экрана** (≈115 мс на кадр в
  интерпретаторе: конверсия 320×240 RGB565 → RGBA8 + nearest-апскейл до 640×480 + интерпретатор
  Wasm). Это витрина корректности и детерминизма, а не скорости; лечится AOT/JIT и нативным
  масштабированием при презентации.
- **Оконный хост** — одно окно фиксированного размера (Linux/X11 проверен; путь Wayland
  компилируется через winit), без resize, геймпада и аудио; рендерер — целочисленный
  пиксель-арт (nearest, без сглаживания). `mandel` пересчитывает текстуру 160×120×64 в
  интерпретаторе (~180–200 мс на клавишу).
- **`fork()` (вызов libc) возвращает `ENOSYS`** в libc-шиме; идея §9 карты реализована на
  уровне рантайма: дешёвый fork состояния для step-ядер (`Runtime::fork` / `commit_from`,
  ADR 0004 — общая голова, ленивый copy-on-write, commit/drop). POSIX-процессы форкать нельзя.
- **Ноль аллокаций хоста на шаг достигнут только в установившемся режиме** (0,000/шаг после
  прогрева для log-only и gfx2d — доказано тестом). Не ноль: первые шаги, растущие пулы, и
  конвертация пути внутри `std::fs` при `FS_WRITE` на Windows (документированное исключение,
  ≤3 временных аллокаций на запись). POSIX-приложения аллоцируют в libc-шиме как обычно
  (kilo 248 / 2048 732 аллокации на сценарий, было 56 тыс. / 185 тыс.).
- **AOT — это транспиляция wasm→C + системный C-компилятор, не JIT** (ADR 0004 §4):
  `stepcore aot <module.wasm> --build out[.so|.dll]` или `--cache DIR` даёт нативную
  разделяемую библиотеку; закоммиченный кэш `dist/aot/` (Linux x86_64) подхватывается сам,
  когда sidecar `.aot` совпадает с хэшем wasm + версией транспилятора; `--aot LIB` /
  `--no-aot` переопределяют (step-ядра — через обёртки `sc_exp_*` с longjmp-ловушками,
  POSIX-модули — через файберы Win32 / ucontext с той же семантикой suspend). Сценарий Spout
  на 65 кадров: **4283 мс → 385 мс (11×)** при том же digest трассы и побайтово том же PNG;
  mandel 328 → 80 мс. Интерпретатор остаётся обязательным запасным профилем (§4.1 карты).
  Ограничения: образы собираются по запросу (без кэша в dist), образ памяти ≤ 1024 страниц,
  обёртка экспорта ≤ 16 параметров, big-endian хосты не поддержаны; `fork()` — только
  интерпретатор.
- **Валидация Wasm структурная** (секции, индексы, лимиты, опкоды); полной проверки типов
  стека операндов нет — ошибки типов/арности ловятся трэпом в рантайме. Ограничители движка:
  4096 страниц (256 МиБ) памяти, 4096 кадров вызовов. Без SIMD/потоков/исключений/GC/tail calls.
- **libc-шим — консольное подмножество**: нет `fork`, `exec`, `mmap`, `ptrace`, `/proc`;
  `fcntl` — `ENOSYS`; обработчики сигналов сохраняются, но не доставляются; `tcgetattr` отдаёт
  нули, `tcsetattr` — no-op; `select` сообщает читаемым только fd 0; `strtod` — десятичный с
  экспонентой (без hex/inf/nan); `sscanf` — практическое подмножество; только статическая линковка.
- **Replay POSIX** записывает ответы эффектов, но не явные сдвиги часов из `tick`. Консольные
  приложения без `sleep` воспроизводятся идентично (kilo и 2048 — проверено). Приложения со
  `sleep` (spout) тоже воспроизводятся идентично, если виртуальные часы двигаются автоматически:
  драйвер replay продвигает дедлайны `sleep`, как живой прогон, и отвечает на `SC_POLL_IN` по
  записанному потоку (spout: 70/70 входов, 137/137 эффектов — проверено).
- **CI** — [.github/workflows/ci.yml](.github/workflows/ci.yml) на `ubuntu-latest` (fmt,
  `cargo test --workspace`, `tools/build-apps.sh` системным clang пересобирает все шесть
  приложений, включая spout, release-сборка, `demo`, `conformance.sh`); те же шаги лежат в
  [tools/ci.workflow.yml](tools/ci.workflow.yml). X11 e2e окна остаётся локальным (нужны xdotool
  и X).

## Своё приложение

- **Step core**: подключить `sdk/step-sdk/stepcore_sdk.h`, экспортировать `memory`, `sc_in_buf`,
  `sc_state_buf`, `step`; собирать
  `clang --target=wasm32 -nostdlib -O2 -Wl,--no-entry -Wl,--export=step -Wl,--export=sc_in_buf -Wl,--export=sc_state_buf -Wl,--export-memory -Wl,--max-memory=<bytes> -Wl,-z,stack-size=65536`.
  Важно: `-Wl,--export-memory` (обычный `--export=memory` с этим wasm-ld падает).
- **POSIX-приложение**: собрать C против `sdk/include` (`-nostdinc -isystem $(clang -print-resource-dir)/include -isystem sdk/include`)
  и слинковать `sdk/libc-shim/crt0.c` + `shim.c` (+ `math.c`), экспортируя `_start`,
  `sc_args_buf`, `memory`. Пример — `tools/build-apps.sh`.
- **SDL 1.2-приложение**: то же, что POSIX, плюс `-I sdk/sdl-shim sdk/sdl-shim/sdl.c`; в
  манифесте `profiles: ["core","gfx2d"]`; `--max-memory` — с запасом на 16-битную поверхность
  ×2 и 4-байтный RGBA-буфер конверсии (для Spout: 16 МБ). Пример — `apps/spout`.
- Добавить `dist/<name>.manifest.json` по [docs/ABI.md §5](docs/ABI.md) (строгий JSON, неизвестные поля отвергаются).

## Структура репозитория

```
crates/stepcore-abi     форматы провода / манифест / трасса    (docs/ABI.md)
crates/stepcore-wasm    парсер wasm MVP + интерпретатор с приостановкой
crates/stepcore-rt      рантайм: машинки процессов, GfxSink, политика, replay
crates/stepcore-gfx     программный gfx2d рендерер + PNG-кодек (ноль зависимостей)
crates/stepcore-cli     бинарь `stepcore` (headless-хост)
crates/stepcore-window  бинарь `stepcore-window` (winit + softbuffer desktop-хост)
sdk/                    C-заголовки, step-core SDK, gfx2d SDK, libc-шим + crt0, SDL 1.2-шим
apps/hello-step, apps/breakout, apps/mandel, apps/kilo, apps/game2048, apps/spout
dist/                   собранные .wasm + manifest.json
scripts/e2e_gfx_window.sh   живой X11 e2e окна (xdotool клавиши + import скриншот)
tests/conformance.sh    conformance уровня CLI
docs/                   ABI, ARCH, BUDGETS, PROVENANCE, ADR, снимки, gifs, DEMO.txt
tools/build-apps.sh     сборка clang -> wasm32
tools/make_gif.py       последовательность PNG-кадров -> анимированный GIF (без зависимостей)
```

## Лицензия

MIT (см. [LICENSE](LICENSE)). Вендоренные исходники приложений сохраняют свои лицензии:
kilo — BSD-2-Clause (`apps/kilo/vendor/LICENSE`), 2048 — MIT (`apps/game2048/vendor/LICENSE`),
Spout — MIT (`apps/spout/vendor/license.txt`).
