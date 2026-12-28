# StepCore

[English](README.md) · **Русский**

![banner](docs/banner.png)

[![tests](https://img.shields.io/badge/tests-93%20rust%20%2B%2014%20demo%20%2B%2016%20conformance-brightgreen)](#тесты-и-доказательства)
[![version](https://img.shields.io/badge/version-0.1.0-blue)](CHANGELOG.md)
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

Это первый работающий срез (этап 0 карты и консольная часть этапа 2): ABI 1.0 + headless-хост,
интерпретатор Wasm без зависимостей с приостановкой/возобновлением, C libc-шим и три
приложения — эталонный `hello-step` плюс **kilo** (текстовый редактор) и **2048** (игра),
пересобранные из оригинальных исходников.

## Что в коробке

| часть | где | что делает |
|---|---|---|
| спецификация ABI 1.0 | [docs/ABI.md](docs/ABI.md) | кадры входа, поток эффектов, манифест, трассы, step-core и POSIX-личность |
| `stepcore-abi` | `crates/stepcore-abi` | строгий бинарный кодек, помощники payload, валидатор manifest JSON, трасса, FNV-1a 64 |
| `stepcore-wasm` | `crates/stepcore-wasm` | парсер/валидатор WebAssembly MVP + интерпретатор с **suspend / resume / yield** (стек вызовов — данные) |
| `stepcore-rt` | `crates/stepcore-rt` | машинки процессов (step + POSIX), очередь эффектов (таймаут, отмена, backpressure, порядок), capability-политика, виртуальные часы, replay трасс |
| CLI `stepcore` | `crates/stepcore-cli` | headless-хост: `run`, `replay`, `budget`, `demo`, экранный ANSI-снимок |
| C SDK | `sdk/` | заголовок step-core SDK, libc-шим + crt0, заголовки |
| портированные приложения | `apps/`, `dist/` | `hello-step` (step core), `kilo` и `game2048` (POSIX, вендоренные исходники без правок) |

Экраны, отрендеренные `stepcore run` из реального байтового потока консоли:

| kilo (пересобран из antirez/kilo) | 2048 (пересобран из mevdschee/2048.c) |
|---|---|
| ![kilo](docs/shots/kilo.png) | ![2048](docs/shots/2048.png) |

## Быстрый старт

Нужны: Rust ≥ 1.75, `clang` с целью wasm32 (`wasm-ld`), `llvm-nm` (проверка импортов/экспортов
в скрипте сборки). Зависимостей-крейтов ноль: только std.

```bash
cargo build --release            # CLI: target/release/stepcore
bash tools/build-apps.sh         # пересборка dist/*.wasm из C-исходников (clang -> wasm32)
./target/release/stepcore demo   # самопроверка end-to-end: ожидается 14/14 checks passed
cargo test --workspace           # 93 Rust-теста
bash tests/conformance.sh ./target/release/stepcore   # 16 проверок conformance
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
apps:  hello-step (step core)                 kilo, game2048 (POSIX, пересобраны из C)
             |                                     |
sdk:   stepcore_sdk.h                       libc-shim (shim.c) + crt0.c
             |                                     |  один импорт: sc.sys(kind, ptr, len)
ABI:   input_frame / effects_stream / manifest.json                          (stepcore-abi)
             |                                     |
runtime: step-машина    |   POSIX-машина (приостановка на блокирующих вызовах)  (stepcore-rt)
             |                                     |
wasm:  интерпретатор WebAssembly MVP с приостановкой/возобновлением           (stepcore-wasm)
             |                                     |
host:  headless CLI: run / replay / budget / demo + ANSI-снимок экрана      (stepcore-cli)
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
  `E-TRAP`/`E-ABI`, а не падение хоста.

## Тесты и доказательства

Реальный вывод этого рабочего дерева лежит в [docs/DEMO.txt](docs/DEMO.txt) и
[docs/CONFORMANCE.txt](docs/CONFORMANCE.txt):

- `cargo test --workspace` → **93 passed** (abi 36, wasm 30, rt unit 7, rt semantics 12, cli 8);
  фаззинг парсера: 60 000 случайных/мутированных wasm-буферов, wire+JSON: 100 000 буферов — без паник.
- `stepcore demo` → **14/14 проверок**: детерминизм и replay hello-step, правка/сохранение и экран
  kilo, ходы и экран 2048, replay для всех трёх.
- `tests/conformance.sh` → **16 passed, 0 failed**.

Измеренные числа (полная таблица и оговорки — в [docs/BUDGETS.md](docs/BUDGETS.md)):

| метрика | измерено |
|---|---|
| размер модуля | hello-step 4 132 Б · kilo 45 885 Б · 2048 32 065 Б |
| время шага (`hello-step`, release) | p50 12,9 мкс · p99 28,2 мкс |
| пик памяти гостя | hello-step 1,25 МБ · kilo 192 КБ · 2048 192 КБ |
| аллокации хоста на шаг | **40,2** (`hello-step`) — цель 0 **пока не достигнута** |
| RSS хоста в бюджетных прогонах | 3,3–5,6 МБ |

## Честные ограничения

Это работающий срез, а не вся карта. Чего **нет**:

- **Нет GUI-хоста desktop, хоста Android, хоста PS Vita, командного буфера gfx2d/gfx3d,
  аудио, сети, spawn и пакетного репозитория.** Зарезервированные виды эффектов отвечают
  `IN_IO_ERR(unsupported)` / `ENOSYS`; ничего не додумано молча (открытые решения владельца из
  §14 карты остаются открытыми, см. [docs/adr/0001-mvp-decisions.md](docs/adr/0001-mvp-decisions.md)).
- **`fork()` возвращает `ENOSYS`** в libc-шиме (§9 карты: идею fork владельца здесь не изобретают).
- **Ноль аллокаций на шаг не достигнут** (измерено 40,2 аллокации/шаг; дальше — арена).
- **Интерпретация, не AOT** — шаг ~13 мкс на этой машине; интерпретатор — обязательный запасной
  профиль §4.1 карты, AOT/JIT встанет за тот же `Instance`/`Host` позже.
- **Валидация Wasm структурная** (секции, индексы, лимиты, опкоды); полной проверки типов
  стека операндов нет — ошибки типов/арности ловятся трэпом в рантайме. Ограничители движка:
  4096 страниц (256 МиБ) памяти, 4096 кадров вызовов. Без SIMD/потоков/исключений/GC/tail calls.
- **libc-шим — консольное подмножество**: нет `fork`, `exec`, `mmap`, `ptrace`, `/proc`;
  `fcntl` — `ENOSYS`; обработчики сигналов сохраняются, но не доставляются; `tcgetattr` отдаёт
  нули, `tcsetattr` — no-op; `select` сообщает читаемым только fd 0; `strtod` — десятичный с
  экспонентой (без hex/inf/nan); `sscanf` — практическое подмножество; только статическая линковка.
- **Replay POSIX** записывает ответы эффектов, но не явные сдвиги часов из `tick`; трассы
  консольных приложений, не вызывающих `sleep`, воспроизводятся идентично (kilo и 2048 — да,
  проверено).
- **CI в GitHub Actions ещё не прогнан** — workflow лежит в [tools/ci.workflow.yml](tools/ci.workflow.yml)
  и локально повторяется тремя командами выше; для push файла workflow нужен scope `workflow`.

## Своё приложение

- **Step core**: подключить `sdk/step-sdk/stepcore_sdk.h`, экспортировать `memory`, `sc_in_buf`,
  `sc_state_buf`, `step`; собирать
  `clang --target=wasm32 -nostdlib -O2 -Wl,--no-entry -Wl,--export=step -Wl,--export=sc_in_buf -Wl,--export=sc_state_buf -Wl,--export-memory -Wl,--max-memory=<bytes> -Wl,-z,stack-size=65536`.
  Важно: `-Wl,--export-memory` (обычный `--export=memory` с этим wasm-ld падает).
- **POSIX-приложение**: собрать C против `sdk/include` (`-nostdinc -isystem $(clang -print-resource-dir)/include -isystem sdk/include`)
  и слинковать `sdk/libc-shim/crt0.c` + `shim.c`, экспортируя `_start`, `sc_args_buf`, `memory`.
  Пример — `tools/build-apps.sh`.
- Добавить `dist/<name>.manifest.json` по [docs/ABI.md §5](docs/ABI.md) (строгий JSON, неизвестные поля отвергаются).

## Структура репозитория

```
crates/stepcore-abi     форматы провода / манифест / трасса    (docs/ABI.md)
crates/stepcore-wasm    парсер wasm MVP + интерпретатор с приостановкой
crates/stepcore-rt      рантайм: машинки процессов, политика, replay
crates/stepcore-cli     бинарь `stepcore`
sdk/                    C-заголовки, step-core SDK, libc-шим + crt0
apps/hello-step, apps/kilo, apps/game2048   исходники (vendor = upstream, sha256 сверены)
dist/                   собранные .wasm + manifest.json
tests/conformance.sh    conformance уровня CLI
docs/                   ABI, ARCH, BUDGETS, PROVENANCE, ADR, снимки, DEMO.txt
tools/build-apps.sh     сборка clang -> wasm32
```

## Лицензия

MIT (см. [LICENSE](LICENSE)). Вендоренные исходники приложений сохраняют свои лицензии:
kilo — BSD-2-Clause (`apps/kilo/vendor/LICENSE`), 2048 — MIT (`apps/game2048/vendor/LICENSE`).
