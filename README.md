<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme-wordmark-dark.svg">
    <img src="docs/readme-wordmark-light.svg" alt="iPixly" width="280">
  </picture>
</h1>

Бесплатная медиатека для Windows. Переносите фотографии, видео и Live Photo с iPhone на компьютер и храните оригиналы у себя, без облака.

[![Скачать для Windows x64](docs/download-windows.svg)](https://github.com/epossope/iPixly/releases/download/v0.2.1/iPixly_0.2.1_x64-setup.exe)

**Версия 0.2.1 · Windows 10/11, 64 бит · предварительный релиз**

### Что умеет iPixly

- Импорт по USB и из папок, проверка файлов и защита от дубликатов.
- Приём по Wi-Fi через LocalSend на iPhone.
- Медиатека с датами, альбомами, избранным, фото и видео.
- Светлая и тёмная темы, управление очередью и собственный выбор папки архива.

Целевой диапазон: iPhone 11 (2019) и новее, SE 2/3, iOS 13–18, 26 и 27; iPad с совместимой системой. Полный список проверенных сочетаний пока формируется. Альбомы и метаданные переносятся только при распознанной структуре Apple. [Совместимость и USB](docs/COMPATIBILITY.md).

### Как начать

1. Нажмите кнопку скачивания и запустите установщик. Он пока не подписан цифровой подписью: Windows может показать предупреждение.
2. Выберите отдельную папку для оригиналов. Для USB подключите разблокированный iPhone и подтвердите доверие. Если служба Apple Mobile Device отсутствует, установите [Apple Devices](https://support.apple.com/ru-ru/120267); открывать её при каждом импорте не нужно.
3. Выберите файлы и запустите импорт. Для Wi-Fi отправьте их через LocalSend и введите PIN, показанный iPixly.

Если видео требует дополнительного декодера, программа предложит скачать бесплатный официальный компонент libmpv с вашего согласия. Он не включён в установщик.

> Не удаляйте оригиналы с телефона, пока не убедитесь, что все нужные файлы перенесены. Перед обновлением сделайте отдельную резервную копию папки данных приложения.

### Разработчикам

Для сборки нужны Windows x64, Rust/MSVC, Node.js, pnpm и WebView2. Установите зависимости командами pnpm --dir app install --frozen-lockfile и cargo fetch --locked; затем соберите интерфейс (pnpm --dir app build) и приложение (cargo build --locked -p ifoto-app --release). Для установщика используется [скрипт публичной сборки](scripts/build-public-release.ps1), который не включает DLL декодера.

[Все версии](https://github.com/epossope/iPixly/releases) · [Что нового в 0.2.1](docs/RELEASE_NOTES_0.2.1.md) · [Декодер](docs/NATIVE_DECODER.md) · [Лицензия MIT](LICENSE) · [Лицензии зависимостей](THIRD_PARTY_NOTICES.md)