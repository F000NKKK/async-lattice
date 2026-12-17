<div align="center">

<a id="top"></a>

# ⚡ Async Lattice

### Runtime-независимые асинхронные примитивы для экосистемы Lattice

[![crates.io](https://img.shields.io/crates/v/async-lattice.svg?cacheSeconds=86400)](https://crates.io/crates/async-lattice)
[![docs.rs](https://img.shields.io/docsrs/async-lattice?cacheSeconds=86400)](https://docs.rs/async-lattice)
[![Downloads](https://img.shields.io/crates/d/async-lattice.svg?cacheSeconds=86400)](https://crates.io/crates/async-lattice)
[![CI](https://github.com/F000NKKK/async-lattice/actions/workflows/ci.yml/badge.svg)](https://github.com/F000NKKK/async-lattice/actions/workflows/ci.yml)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](LICENSE)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](Cargo.toml)

![Linux](https://img.shields.io/badge/Linux-supported-success)
![Windows](https://img.shields.io/badge/Windows-supported-success)
![macOS](https://img.shields.io/badge/macOS-supported-success)

[🇺🇸 English](README.md) | 🇷🇺 **Русский**

[Возможности](#-ключевые-возможности) • [Платформы](#-поддерживаемые-платформы) • [Установка](#-установка) • [Быстрый старт](#-быстрый-старт) • [API](#-поверхность-api)

</div>

---

## 📖 Обзор

**Async Lattice** — общий crate асинхронных примитивов, не зависящих от
runtime, для сетевого стека Lattice. Он содержит контракт executor'а,
принадлежащий приложению, помощники дедлайнов и ограниченный справедливый
семафор, ограниченные каналы событий и регистрацию пробуждения, однократное завершение и повторяемые уведомления.

Библиотеки принимают `BackgroundExecutor` от приложения и не запускают
свой рантайм. В экосистеме Lattice этот контракт реализует нативный
`RuntimeHandle`; зависимостей от Tokio и async-io у Async Lattice нет.

Ядро зависит только от **Mem Materia Core** для владения памятью и никогда
не запускает потоки, задачи или реакторы. Фасад опционально предоставляет
нативный бэкенд.

## Архитектура workspace

| Крейт | Назначение |
| --- | --- |
| `async-lattice-core` | Переносимые асинхронные примитивы |
| `async-lattice-platform` | Контракты готовности I/O |
| `async-lattice-backend-linux` | Собственный epoll/eventfd |
| `async-lattice-backend-darwin` | Нативный kqueue/EVFILT_USER |
| `async-lattice-backend-windows` | Нативный Winsock WSAPoll |
| `async-lattice-backend-native` | Общий реактор, ожидания и таймеры |
| `async-lattice` | Публичный фасад, опциональный feature `native` |

На Linux, macOS и Windows приложение явно выбирает режим. Runtime работает на
потоке вызывающего кода. ThreadPool запускает заданное ненулевое число рабочих
потоков, каждый со своим реактором, FIFO-планировщиком и очередью таймеров.
Задачи распределяются по кругу и не переезжают между потоками. Для регистрации
сокетов используется дескриптор выбранного потока. Остановка отменяет ожидающие
задачи и дожидается потоков; отдельного пула блокирующих операций пока нет.

### 🎯 Почему Async Lattice?

- **🚫 Runtime выбираете вы**: ни один публичный элемент не упоминает
  планировщик; таймеры предоставляет приложение через
  `BackgroundExecutor::sleep` либо напрямую.
- **🧱 Каноническая память ядра**: CI допускает только Materia Core в обычных
  зависимостях. Нативный бэкенд подключается отдельно.
- **⚖️ Справедливость по построению**: семафор выдаёт разрешения в порядке
  FIFO; новичок при ожидающей очереди никогда не обгонит её.
- **🛡️ Проверенная конкурентность**: регистрация waker'ов, передачи при
  release/cancel/close и каскады после нескольких освобождений покрыты
  детерминированными тестами чередований — без пауз по настенным часам.
- **🧩 Интеграция с семейством**: крейты Lattice используют эти примитивы
  через стабильные re-export'ы, поэтому вся экосистема разделяет один
  выверенный контракт вместо копирования тонкой асинхронной обвязки.

Рабочая область использует опубликованные Mem Materia 0.5.0 и Cap Potentia 0.1.0. Планировщик переиспользует слоты Materia Core с проверкой поколения; публичные API запуска и отмены не изменились.

> **Релиз 0.5.0:** Rust 1.100+, редакция 2024.
> История релизов — в [CHANGELOG.md](CHANGELOG.md).

Для проверки архивов core и platform запустите
`python3 scripts/check_packages.py` (Python 3.11+). Проверка использует
опубликованные крейты Materia и Cap Potentia из crates.io, закреплённые
в Cargo.lock, без локальной подмены источника.

## 🌟 Ключевые возможности

### Контракт executor'а
- ✅ **`BackgroundExecutor`**: приложение предоставляет `spawn` и `sleep`;
  библиотека никогда не запускает runtime
- ✅ **`BackgroundTask`**: handle отмены с `is_finished` и `cancel`;
  повторный вызов безопасен по контракту
- ✅ **`BoxTask`**: готовый алиас boxed-задачи для авторов адаптеров

### Дедлайны
- ✅ **`Sleep`**: одноразовый дедлайн на таймере executor'а;
  ожидается напрямую через `.await`
- ✅ **`timeout`**: гонка любого future с дедлайном — `Ok(value)`
  или `Err(TimeoutError::Elapsed)`
- ✅ **Детерминированная уборка**: проигравший в гонке уничтожается, его
  ресурсы освобождаются

### Семафор
- ✅ **Ограниченные FIFO-справедливые разрешения** с `acquire`,
  `acquire_owned` и `try_acquire`
- ✅ **Безопасность отмены/drop**: уничтожение ожидающего убирает его из
  очереди; drop разрешения передаёт его следующему
- ✅ **`close`** будит всех ожидающих с типизированной ошибкой; выданные
  разрешения остаются действительными

## 💻 Поддерживаемые платформы

| Примитив | Linux | Windows | macOS |
|---|:---:|:---:|:---:|
| **Контракт executor'а** (`BackgroundExecutor`, `BackgroundTask`, `BoxTask`) | ✅ | ✅ | ✅ |
| **Дедлайны** (`Sleep`, `timeout`, `TimeoutError`) | ✅ | ✅ | ✅ |
| **Семафор** (`Semaphore`, `Permit`, `OwnedPermit`, ...) | ✅ | ✅ | ✅ |

Ядро использует `std` и Mem Materia Core. Нативный ввод-вывод изолирован
в бэкендах. Для 0.4.0 нативный CI прошёл на Linux и Windows; macOS проверена
кросс-компиляцией, но нативный раннер на этапе подготовки релиза был недоступен.
Кросс-компиляция не заменяет запуск тестов на macOS. Статус проверок для конкретной версии указан в [журнале изменений](CHANGELOG.md).

## 📦 Установка

```toml
[dependencies]
async-lattice = "0.5.0"
# Опциональные нативный runtime и провайдеры готовности:
# async-lattice = { version = "0.5.0", features = ["native"] }
```

По умолчанию фасад не запускает runtime и не выбирает нативный backend.
Все семь крейтов имеют версию 0.5.0.

| Крейт | Реестр | Документация |
| --- | --- | --- |
| `async-lattice` | [crates.io](https://crates.io/crates/async-lattice) | [docs.rs](https://docs.rs/async-lattice) |
| `async-lattice-core` | [crates.io](https://crates.io/crates/async-lattice-core) | [docs.rs](https://docs.rs/async-lattice-core) |
| `async-lattice-platform` | [crates.io](https://crates.io/crates/async-lattice-platform) | [docs.rs](https://docs.rs/async-lattice-platform) |
| `async-lattice-backend-native` | [crates.io](https://crates.io/crates/async-lattice-backend-native) | [docs.rs](https://docs.rs/async-lattice-backend-native) |
| `async-lattice-backend-linux` | [crates.io](https://crates.io/crates/async-lattice-backend-linux) | [docs.rs](https://docs.rs/async-lattice-backend-linux) |
| `async-lattice-backend-darwin` | [crates.io](https://crates.io/crates/async-lattice-backend-darwin) | [docs.rs](https://docs.rs/async-lattice-backend-darwin) |
| `async-lattice-backend-windows` | [crates.io](https://crates.io/crates/async-lattice-backend-windows) | [docs.rs](https://docs.rs/async-lattice-backend-windows) |

## 🎓 Быстрый старт

Создайте приложение, подключите нативный бэкенд и вставьте пример в
`src/main.rs`:

```sh
cargo new async-demo
cd async-demo
cargo add async-lattice@0.5.0 --features native
```

Запустите `cargo run`. Пример берёт и возвращает разрешение семафора и ждёт
таймер на вызывающем потоке. Для параллельного запуска см.
[пример ThreadPool](crates/async-lattice/README.md#quick-start).

```rust
use std::{
    io,
    time::{Duration, Instant},
};

use async_lattice::{
    native::Runtime,
    runtime::{semaphore::Semaphore, timer::timeout_at},
};

fn main() -> io::Result<()> {
    let mut runtime = Runtime::new()?;
    let handle = runtime.handle();
    let deadline = Instant::now() + Duration::from_secs(5);

    let result = runtime.block_on_until(deadline, async {
        let semaphore = Semaphore::new(4);
        let permit = semaphore.acquire().await.expect("semaphore open");
        assert_eq!(semaphore.available_permits(), 3);

        let result = timeout_at(&handle, deadline, async {
            handle
                .reactor()
                .sleep_until(Instant::now() + Duration::from_millis(1))
                .await;
            "done"
        })
        .await;
        drop(permit);
        assert_eq!(semaphore.available_permits(), 4);
        result
    })?;
    assert_eq!(result.map_err(io::Error::other)?, "done");
    Ok(())
}
```

<a id="поверхность-api"></a>

## 🧩 Поверхность API

| Элемент | Путь | Назначение |
|---|---|---|
| `BackgroundExecutor` | `async_lattice::executor` | Предоставляемый приложением `spawn` + `sleep` |
| `BackgroundTask` | `async_lattice::executor` | Handle отмены (`is_finished`, `cancel`) |
| `BoxTask` | `async_lattice::executor` | `Pin<Box<dyn Future<Output = ()> + Send>>` |
| `Sleep` | `async_lattice::runtime::timer` | Одноразовый дедлайн на таймере executor'а |
| `timeout`, `TimeoutError` | `async_lattice::runtime::timer` | Гонка future с дедлайном |
| `Semaphore`, `Permit`, `OwnedPermit`, `Acquire`, `AcquireOwned`, `TryAcquireError`, `AcquireError` | `async_lattice::runtime::semaphore` | Ограниченный FIFO-справедливый пул разрешений |
| `TaskSpawner`, `TaskSet` | `async_lattice::executor` | Типизированные дескрипторы и управление группой задач |
| `Runtime`, `ThreadPool` | `async_lattice::native` | Runtime на вызывающем потоке и явный пул воркеров |
| `Capability`, `CapabilityProvider` | `async_lattice::platform` | Переносимый контракт готовности |
| `AsyncSlabPool` | `async_lattice::memory` | Опциональные переиспользуемые буферы Materia |

### Переход с 0.3

- Гонки с таймером возвращают стандартный `Result<T, TimeoutError>`. Для
  `Sleep` используйте `.await`, для boxed-таймеров — те же общие функции.
- Вместо флагов ОС используйте `Capability::IO_READINESS`. Реализация
  провайдера задаёт `type Set = Capability`; флаги CPU определяет Materia.
- В `async_lattice::io` используйте канонические имена Materia.
  Асинхронный пул и его ошибка выдачи находятся в опциональном модуле `memory`.

### Асинхронные макросы

Единый импорт `use async_lattice::prelude::*;` предоставляет общие
асинхронные макросы. `pin!` и `ready!` — прямые реэкспорты стандартных
макросов Rust, без изменения поведения или накладных расходов обёртки.
`select!` использует гонку двух Future с приоритетом первой ветви.
Макросы не добавляют зависимостей, аллокаций или клонирования данных.

## 🧪 Тестирование

Фича `test-support` открывает детерминированный тестовый драйвер.
Запуск тестов всего workspace со всеми опциональными фичами:

```bash
cargo test --workspace --all-features
```

## 📄 Лицензия

Распространяется по [Mozilla Public License 2.0](LICENSE).

## Замер режимов выполнения

Одинаковые пачки вычислений и ожиданий выполняются синхронно, на одном
async-потоке и в нативном пуле:

```sh
cargo run --release -p async-lattice --features native --example native_modes_bench -- 4
```

Пример меняет порядок режимов, сверяет результаты и показывает медиану и
p10–p90 по 11 прогонам без учёта запуска рантайма. Производительность DNS
и TUN/TAP этот замер не оценивает.

### Асинхронная аренда памяти

Фича `materia-pool` предоставляет `async_lattice::memory::AsyncSlabPool`
с явно заданным размером пула Materia. `borrow().await` заимствует слот без
увеличения счётчика ссылок; `acquire().await` возвращает независимого
владельца. Обе операции используют общую FIFO-очередь и освобождают слот
до пробуждения ожидающего. Нет таймера, рабочего потока, скрытой аллокации
или копии пакета. Materia инициализирует память при получении слота;
затраты на конкуренцию и инициализацию ещё не измерены.

### Выпуск воркспейса

Версия 0.5.0 уже подготовлена. После CI публикуйте без повторного бампа:
`bash scripts/release.sh --publish-all --no-bump`.

Запиши изменения в раздел `## [Unreleased]` файла `CHANGELOG.md` и закоммить
их. На чистой ветке `main` команда `bash scripts/release.sh --publish-all
--minor --dry-run` покажет общий бамп. `--no-publish` создаёт только локальный
коммит релиза. Для публикации нужны доступ к реестру Cargo и авторизованный
`gh`. Сначала проверяется сборка с закреплёнными зависимостями и публикуются
пакеты в порядке зависимостей; тег и GitHub-релиз создаются лишь после
появления всех крейтов в реестре. После сбоя запусти на том же коммите
`bash scripts/release.sh --publish-all --no-bump`.
