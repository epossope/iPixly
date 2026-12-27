# iPixly: будущая облачная сверка после count-only (OFF)

Отдельная локальная ветка codex/icloud-sync-planner от
6202d91a5ab668afb515c512f61f68ba2a0dbacc. Действующая активационная ветка
count-only не изменена. Никакого реального Apple входа, сети iCloud,
телефона, личного архива, импорта, скачивания фото, удаления, сборки,
установки или публикации. Код только Python/SQLite синтетическая модель,
LIVE_CLOUD_SYNC=False. Не интегрирован в iPixly, не production.

## Факты из первичных источников

* iMazing https://imazing.com/guides/how-to-manage-and-transfer-photos-between-iphone-ipad-and-computer?category=photos
  при экспорте объекта, чей оригинал находится в iCloud, предлагает вход
  владельца и загрузку. Windows release notes
  https://downloads.imazing.com/windows/iMazing/3.6.5/release-notes.html
  заявляют хранение учётных данных через Windows credentials/macOS keychain.
  Закрытый сетевой протокол не раскрывается. Практическая идея — сначала
  конкретный объект выбранного телефона, облако только для недостающего
  оригинала, а не автоматически весь аккаунт в папку устройства.
* CopyTrans https://www.copytrans.net/copytranscloudly/ поддерживает
  облачные оригиналы, альбомы и обновление библиотеки; другие функции
  включая удаление/запись нам не нужны. Не утверждаем протокол Apple API.
* icloudpd v1.36.2
  https://github.com/icloud-photos-downloader/icloud_photos_downloader/blob/v1.36.2/src/pyicloud_ipd/services/photos.py
  строки 849–877 перечисляют отдельно CPLAsset и CPLMaster; masterRef
  связывает объект с мастер-ресурсом, один мастер может быть общим для
  двух логических записей. PhotoAsset.id (1092) возвращает MASTER recordName.
  https://github.com/icloud-photos-downloader/icloud_photos_downloader/blob/v1.36.2/src/icloudpd/base.py
  строки 2035–2048 используют полный asset_record.recordName отдельно.
  Следовательно, сопоставление только по master id, name-id7, имени, размеру
  или времени ошибочно. Публичный CLI не документирует строгий выбор по
  полному logical asset id; нужен отдельный read-only adapter.
  Параметр getCurrentSyncToken указан, но upstream TODO о syncToken не
  доказывает стабильность снимка/курсора; пагинация startRank меняется при
  вставках/удалениях. Range start и Content-Range поддержаны, но не доказывают
  неизменность оригинала. Никакого автоматического удаления/прореживания/
  изменения EXIF/альбомов/удалённых объектов.
* Apple PhotoKit официально предоставляет PHCloudIdentifier и mapping
  локальных идентификаторов на Apple-платформах:
  https://developer.apple.com/documentation/photos/phphotolibrary/cloudidentifiermappings%28forlocalidentifiers%3A%29?changes=latest_minor
  https://developer.apple.com/documentation/photos/phphotolibrary/localidentifiermappingsforsyncedcloudidentifiers%3A?changes=__1&language=objc
  (второй вариант ищет именно synced identifier, не content matching).
  Это не доказывает, что внутренний ZCLOUDASSETGUID равен private CPLAsset
  recordName и не даёт Windows API к аккаунту. Источники судебной SQLite
  аналитики, например
  https://github.com/pecca86/Photos.Sqlite_Queries/blob/main/iOS_12_Photos.sqlite_Query
  показывают отдельное поле ZCLOUDASSETGUID в старой схеме, не универсальную
  семантику iOS 26/27. Не считать Mac- или старую схему доказательством.
* Apple https://support.apple.com/en-ca/111762 подтверждает официальные
  Unmodified Originals через iCloud.com, до 1000 выбранных объектов за раз.
  Удаление на устройстве синхронизируется с iCloud/остальными устройствами.
  Не изменяем облако. Локальный экспорт официального клиента остаётся
  альтернативой, не обязательным условием экспериментального direct входа.

## QR / безопасная авторизация

Apple https://support.apple.com/en-euro/guide/icloud/mm281e3e7d/1.0/icloud/1.0
официально поддерживает браузерный Sign in with Passkey QR (при условиях
iCloud Keychain и iOS/iPadOS 17+). Это вход на iCloud.com, не право стороннего
приложения использовать личные Photos. Sign in with Apple
https://developer.apple.com/documentation/xcode/configuring-sign-in-with-apple
авторизует собственное приложение/identity; CloudKit
https://developer.apple.com/documentation/cloudkit/enabling-cloudkit-in-your-app
использует контейнер данных самого приложения. Публичного делегирования
персонального Photos API из браузерной QR-сессии не подтверждено.

Поэтому QR может открывать **официальную страницу для ручного экспорта**,
но не передавать cookies/session/access tokens в iPixly. Не извлекать
браузерные cookies, не внедряться в браузерный WebView для захвата сессии,
не пересылать пароль/2FA/токены. Audited icloudpd лаборатория использует
обычный локальный SRP+2FA, сессию только в памяти и проверенный prepared
send; фактический вход ещё не проведён. ADP не отключать:
https://support.apple.com/en-us/102651 объясняет E2E protection.
Если владелец отдельно согласует Web access с подтверждением на доверенном
устройстве, это отдельный штатный flow (upstream authentication.md).
Неподдерживаемый ADP/SMS/FIDO/QR/endpoint — остановиться, не обходить.
Нативный AppContainer internetClient позволяет широкую исходящую сеть;
host-specific policy на уровне приложения, не системный firewall.

## Фаза 1 — доказать соответствие, затем допустить только нужные роли

1. Сначала согласованный count-only в отдельном защищённом harness,
   затем отдельно разрешённая агрегатная сверка logical IDs. Снимок
   PhotoDB текущего проверенного устройства coherent SQLite+WAL, существующие
   видимые/не скрытые/не удалённые и версия схемы. В core/apple_metadata.rs
   уже есть visible primary coverage, но нет проверенного Cloud GUID adapter
   для данного реального устройства. Новый адаптер должен читать точные
   ZUUID (local), ZCLOUDASSETGUID (opaque, optional) только при наличии
   доказанных колонок/типов, не логировать их. Устройство известно по
   существующему validated pairing/enrollment; архив — физическая identity
   ArchiveGuard из core/apple_archive_bindings.rs, не строка пути.
2. Account identity — стабильный opaque идентификатор из доказанной
   авторизованной сессии (не email и не пароль). Personal и Shared library
   (точный library/zone record, не просто имя) отдельно. Два телефона с одним
   Apple ID не равны друг другу. Explicit владелец выбирает привязку
   device + physical archive + account + library/zone + epoch.
3. Сверка только полных точных opaque cloud GUID и CPLAsset recordName.
   Ни case-folding, ни обрезка, ни master ID, ни UUID эвристика; local UUID
   нормализуется только как UUID. Агрегаты уникально совпавших, неоднозначных,
   не совпавших. Один local UUID с двумя cloud IDs или наоборот — ambiguous.
   Никакой автоматической глобальной выдачи mapping_proven по совпадению
   нескольких образцов. Для каждого объёкта источник и роль должны быть
   доказаны; реальные агрегаты/источники не проверялись.
4. Только ожидаемые недостающие original_still/original_video/
   original_live_motion. Сохранённый USB/Wi-Fi ресурс пропускается только
   после актуальной верификации каталога/Store и точного поколения облачного
   ресурса, не по размерам. Если local Live still есть, можно получить
   только доказанную недостающую original motion role. Нужна точная
   embedded pair identity; имя/соседний MOV не доказательство. Отдельные
   RAW+JPEG/adjusted resources позже, только proven original roles,
   никаких преобразований или перепутанных альтернатив.
   Старый удалённый/пропавший/повреждённый ресурс никогда не возрождаем
   автоматически. Новый источник не получает весь аккаунт/неизвестные
   объекты. Store выполняет actual SHA-256 + size + held file identity,
   atomic no-clobber и dedup по байтам, сохраняет отдельные логические
   Apple объекты даже при общем мастере/одинаковом SHA. POC не публикует файлы.

## Фаза 2 — долговременная сверка и докачка

Синтетическая SQLite модель cloud_sync_planner.py:
* DB содержит лишь HMAC keyed технические идентификаторы: scope, revision,
  logical role, resource/version, stage. Raw GUID/Apple ID/account/paths
  не сохраняются; SHA/offset/размер технические, локальные защищённые
  метаданные. В production ключ случайный per archive, Windows DPAPI/ACL,
  не тот синтетический ключ теста. Учётные данные и session tokens отдельно,
  не в журнале. Смена epoch отменяет старые права; стабильная история
  device+physical archive переживает epoch, чтобы не восстановить удалённое.
* Cursor stable только с проверенным cloud revision + coherent phone
  snapshot revision. При отсутствии/изменении cloud revision — новый
  generation, cursor 0, stale tickets отклоняются, доказанная история
  не теряется. Полный roster CPLAsset всех логических записей в response
  определяет rank, включая unmatched master; не число Live ресурсов или
  masters. Только полностью подтверждённая страница без pending
  публикаций продвигает checkpoint в транзакции. Replay pending страницы
  должен совпасть по exact fingerprint, уже settled receipt идемпотентен.
  Неизвестные аккаунт-объекты проходят как out-of-scope, не наши сохранённые
  фото; отсутствующие ожидаемые target roles дают complete=false даже
  при конце списка. Не выдавать latest count или конец offset за полную
  сверку. Новый полный проход по явному Check now/после неполного.
* Durable partial: scope+page generation+resource+version+revision+
  physical stage identity+expected size+bytes_done+prefix SHA. Сохранять
  после fsync проверенной собственной staging; отказ на смене stage,
  меньшем offset или смене SHA при том же offset. Resume только если
  текущий local prefix SHA и независимый полностью перечитанный remote
  prefix SHA совпали с durable. ETag/size/mtime/fingerprint — не SHA.
  Если remote range отклонён/identity неизвестна/206 неверен/проверка prefix
  невозможна, безопасно перескачать с нуля; partial не показывать как
  оригинал. Блок actual download проверяет полные bytes+hash и Store
  publication, затем transaction receipt. В будущем range resume можно
  ускорить только при доказанном remote hash; не обещаем скорость заранее.
* Реальная версия должна reuse exact существующий Store, каталог/queue
  и per-archive worker gate; map verified snapshot один раз (POC повторно
  собирает bounded mapping на page, не performance implementation).
  Не держать транзакцию во время сети, одна durable публикация,
  cooperative pause/cancel/rebind, stale receipt fail-closed.
  Не хранить безгранично старые pending generations: bounded retention/
  compaction только технических записей после reconciliation,
  сохранять verified history. Реально интегрировать идемпотентный Store
  receipt-after-crash; API receipt в POC синтетический, не доказательство
  физической записи. Ни одного реального file read/download/delete.
  HMAC key, generation, staging identity и local metadata schema
  мигрировать только после production review/backsafe tests.

## Проверки и реальные следующие ступени

24/24 synthetic Python tests: duplicate/ambiguity/role and account scope,
same-master distinct logical objects, partial Live only missing motion,
old deleted/history across binding epoch, cursor roster vs role count,
pending page restart/idempotent publication, unknown/changed revision,
partial durable/restart/rebind and exact prefix, cancelled scope stale receipt,
no raw IDs persisted, no activated cloud transport.
Python 3.10 existing stdlib SQLite, temporary DB only, no wheel install.
Run from tools/icloud-direct-lab: python -B -m unittest -v test_cloud_sync_planner.

Следующая реальная проверка только когда владелец и телефон доступны:
count-only success; read-only phone/cloud aggregate exact ID overlap per
bound library; один небольшой original missing role with actual SHA and
Store verification; compare USB/WiFi/Cloud same asset and partial Live;
two phones same Apple ID and Shared separation; pause/reconnect/restart,
changed source/renamed/removed and old deleted; real remote prefix/full
recovery and stable revision semantics. Пока ни одного такого реального
облачного теста нет. Явно не активировать и не публиковать этот POC.


## Защита раздельных архивов в офлайн-планировщике

Регистрация теперь отдельное действие: `Planner.register(binding)`. Это только
синтетическая модель доверенного разрешения, НЕ реальная авторизация Apple.
Будущий native backend обязан получить устройство и физический архив из уже
проверенного Apple Registry/ArchiveGuard, подтвердить устойчивый идентификатор
реального аккаунта, библиотеки и зоны, и удерживать действующий writer gate.
Не передавать сюда путь, ярлык, email или произвольную строку от webview вместо
нативного идентификатора. Пока LIVE_CLOUD_SYNC=false; сетевого клиента нет.

Постоянная таблица grants хранит HMAC технических идентификаторов: одному
устройству принадлежит ровно один физический архив, у архива ровно один
владелец; закреплённые аккаунт, библиотека и зона неизменяемы. Даже отменённая
привязка резервирует архив. Повторная регистрация того же активного epoch
идемпотентна; следующий epoch возможен только после явной отмены прежнего и
при неизменной идентичности. Автоматическое переназначение, смена аккаунта
или архива в модели запрещены. Старый epoch не возобновляется и не может
получать страницы, подтверждать публикацию или создавать partial. Другие
телефоны с другими аккаунтами могут параллельно иметь те же UUID/GUID,
но только в собственных архивах; их tickets/receipts несовместимы по scope.
Правильность реальной привязки, токена и физического каталога остаётся
обязательной отдельной native проверкой, а не свойством переданной строки.

Снимок имеет неизменяемый HMAC commitment всех фактов по текущей привязке:
UUID, GUID, роль, proof, состояние, подтверждённая версия, размер и SHA;
порядок строк неважен, количество повторов важно. Сам revision включает факт
доказанной стабильности. Страница, replay, подтверждение, partial и commit
перепроверяют актуальные `current_rows` и разрешение; обнаруженное изменение
mapping/state при том же revision необратимо инвалидирует этот проход до
нового достоверного revision. Устаревшие revision нельзя снова сделать
активными. Сетевой адаптер должен дополнительно проверять действующий
нативный grant, tombstone, очередь и удерживаемый физический архив до
запроса/сохранения/публикации под общим writer gate; synthetic receipt не
доказательство публикации. Если локальное состояние меняется, создаётся
новый подтверждённый снимок, а собственные уже принятые receipts сохраняются
в журнале. Нельзя просто повторно передавать старые rows в обход проверки.

Ключ манифеста идентифицируется HMAC, неверный ключ, отсутствующая таблица
владения или непустой старый манифест без подтверждённых grants приводят к
отказу (никакой автоматической миграции, очистки истории или перепривязки).
Проверено 24/24 синтетических теста, включая два аккаунта с одинаковыми
логическими GUID/UUID, конфликт архивов, отмену/перезапуск epoch, смену
mapping, удаление после pending, устаревшие receipts и отказ при неверном
ключе. Никаких реальных аккаунтов, фото, сетевых запросов или архивов.
