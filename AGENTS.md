# AGENTS.md — Reglas del proyecto WinDust (`windust.exe`)

## Visión
**WinDust** (`windust.exe`) es un orquestador open-source (licencia **MIT**) escrito 100% en Rust para Windows 11 (build >= 22000) que combina:
1. Debloat seguro y reversible mediante políticas oficiales (GPO/Registro de Windows 11 + políticas `Just the Browser` para Chrome, Edge y Brave).
2. Instalación verificada e híbrida de reemplazos nativos en Rust y C/C++ ultraligeros: **WinGet** (`--exact --source winget`) y **GitHub Releases portables** (`.exe` portable o `.zip`) con verificación SHA-256 obligatoria en `%LOCALAPPDATA%\WinDust\apps\<id>`.
3. Integración real 100% reversible offline (IFEO opt-in solo para targets permitidos, servicio `WSearch` vinculado a Everything, políticas, autostart/accesos directos gestionados y Punto de Restauración best-effort).
4. Motor transaccional con pre-flight check, fase previa de prefetch + SHA-256, Write-Ahead Journal atómico (`tmp` + `rename`), auto-rollback LIFO (`--keep-partial` opcional), protección absoluta de apps preexistentes y subcomando `doctor` con detección y reparación de drift.

## Arquitectura obligatoria (Cargo Workspace)
- `crates/catalog`: Contratos (`schema.rs`, `trust.rs`), parser y validador estricto de `catalog.toml` (embebido con `include_str!`, caché firmado Ed25519 o `--catalog <ruta>`) y soporte de `profile.toml` (`export` / `apply --profile-file`).
- `crates/winops`: Contratos (`traits.rs`) e implementaciones Win32/Registro/SCM/IFEO/Políticas/Proveedores (`WinGetProvider`, `GitHubReleaseProvider` sobre trait extensible `PackageProvider`) + `MockSystemBackend` completo para tests.
- `crates/core`: Planificador, Pre-flight check, Prefetch + SHA-256, Write-Ahead Journal atómico (`SessionKind::Apply | Repair`), `LiveStateSnapshot` de solo lectura, `ExportFormat` (`toml` / `ps1`), motor transaccional `apply`/`rollback` y `doctor`.
- `crates/cli`: CLI pura en `clap` (`plan`, `apply`, `rollback`, `status`, `doctor`, `export`, `catalog sync`) + TUI interactiva en `ratatui` al ejecutar `windust` sin subcomando.
- `crates/gui`: Interfaz gráfica nativa oscura en `eframe`/`egui` (`windust-gui.exe`, `glow` por defecto + feature opcional `wgpu`), 0% CPU en reposo y cero emojis.

## Invariantes de seguridad y contratos (NO NEGOCIABLES)
1. **Protecciones del SO intactas:** NUNCA desactivar Windows Defender, SmartScreen, Firewall base ni Windows Update.
2. **Shell y UserChoice intactos:** NUNCA eliminar, parchear ni reemplazar `explorer.exe`. NUNCA mutar `UserChoice` (`UCPD.sys`) ni desinstalar paquetes Appx en el MVP. (Como máximo ofrecer opcionalmente abrir `ms-settings:defaultapps` tras `apply` interactivo, nunca en `--non-interactive`).
3. **IFEO seguro y comillas obligatorias:**
   - Permitir IFEO únicamente sobre `ALLOWED_IFEO_TARGETS` (`taskmgr.exe`).
   - Entrecomillar SIEMPRE las rutas con `"..."` (`quote_windows_path`) al escribir `IFEO\Debugger` y `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
   - No forzar IFEO sobre un ejecutable portable que no declare soporte explícito de launcher para `argv[1]` (`taskmgr.exe`).
4. **Transaccionalidad y Rollback real:**
   - Toda operación mutante DEBE soportar `--dry-run` sin modificar el SO ni crear journal.
   - Prefetch + verificación SHA-256 de todos los assets `github_release` DEBE completarse antes de la primera mutación al SO.
   - Escribir el estado previo exacto en el journal atómicamente (`tmp` + `sync_all` + `rename`) ANTES de ejecutar cada paso.
   - Apps detectadas como preexistentes se marcan `preexisting: true` y JAMÁS se desinstalan en `rollback`.
   - `JournalSession` distingue `session_kind: Apply | Repair` con `parent_apply_session_id`; `rollback --last` revierte la última sesión `Apply` y cualquier `Repair` posterior dependiente, restaurando el `prior` original previo al `Apply`.
   - Un fallo best-effort de `CreateRestorePoint` (cooldown 24 h / Protección del Sistema desactivada / Sandbox) se registra como warning y NUNCA dispara auto-rollback.
5. **Hardening de proveedores y descargas:**
   - `crates/catalog` rechaza cualquier entrada `github_release` sin SHA-256 válido de 64 caracteres hex o con URL fuera de `https://github.com/<owner>/<repo>/releases/download/` (incluso con `--catalog`).
   - Los assets `github_release` deben ser estrictamente portables (`PortableExe` o `PortableZip`, nunca instaladores setup/NSIS). Extracción ZIP protegida contra Zip Slip (`enclosed_name()`).
   - `Downloader` limita el tamaño máximo por artefacto (`MAX_DOWNLOAD_BYTES = 250 MiB`) y permite redirects HTTPS únicamente hacia `github.com` y `*.githubusercontent.com`.
   - `WinGetProvider` invoca siempre `--exact --source winget` y trata el código de salida `0x8A15002B` (`-1978335189`, paquete ya instalado / sin actualización aplicable) como éxito sin disparar auto-rollback.
6. **Pre-check UAC granular y Pre-flight:**
   - No exigir Administrador para `plan`, `status`, `doctor` (solo lectura), `export` ni `--dry-run`. Exigir Admin solo cuando el plan real contenga pasos HKLM/SCM/IFEO/RestorePoint.
   - Pre-flight antes de `apply`: Windows 11 build `>= 22000`, disponibilidad de WinGet según plan, espacio libre en disco, detección de pending reboot de Windows Update (`--force-pending-reboot` para omitir).
7. **Aislamiento de tests:** `cargo test` JAMÁS debe mutar el registro, servicios, WinGet ni el filesystem del host fuera de directorios temporales; toda interacción con Windows va detrás de `SystemBackend` y se prueba contra `MockSystemBackend`.
8. **Sincronización firmada del catálogo (`catalog sync`, v0.2):**
   - `catalog sync` SIEMPRE es explícito bajo acción del usuario: JAMÁS realizar tráfico de red silencioso al abrir `windust` o `windust-gui`.
   - Restringir las descargas estrictamente a HTTPS en `github.com` / `raw.githubusercontent.com` (y validar límites de tamaño).
   - Verificar la firma criptográfica **Ed25519** (`verify_strict` contra clave pública embebida o clave de test) ANTES de aceptar o escribir el catálogo en caché.
   - Ante cualquier error de red, validación o firma inválida, hacer SIEMPRE fallback seguro al catálogo embebido (`CatalogTrustState::Embedded`) sin degradar el funcionamiento offline.
9. **Exportación PowerShell auditable (`export --format ps1`, v0.2):**
   - `export --format ps1` DEBE generar PowerShell plano, legible, comentado y determinista (nunca comandos ofuscados, `-EncodedCommand`, ni cargas en Base64).
10. **Frontera Tier 0 vs. Tier 1, Task Scheduler, Upgrade y Mantenimiento (v0.3):**
    - **Tier 0 intacto:** Ninguna funcionalidad de v0.3 puede desactivar Defender, SmartScreen, Firewall base, Windows Update (`wuauserv`/`NoAutoUpdate`), ni mutar `explorer.exe` o `UserChoice`. Las políticas WUfB *Security-Only* usan exclusivamente claves oficiales de diferimiento (`ProductVersion`, `TargetReleaseVersion`, `TargetReleaseVersionInfo`, `Defer*`, `ExcludeWUDriversInQualityUpdate`).
    - **Tareas programadas (`TaskSchedulerOps`):** NUNCA eliminar tareas del sistema de Windows; únicamente deshabilitar/rehabilitar guardando `prior_enabled` en el WAL. Decodificar salida XML en UTF-16 LE (con/sin BOM) y UTF-8 (ausencia de `<Enabled>` en `<Settings>` = `true`). Si la tarea no existe en la build, tratar como `NotPresent` (warning, nunca auto-rollback). La creación/borrado de tareas propias queda restringida estrictamente al prefijo `\WinDust\`.
    - **Tier 1 explícito (`--allow-tier1` / confirmación reforzada en GUI):** Appx Debloat (guardando `PackageFamilyName` + `StoreId` con aviso de restauración online vía Microsoft Store/WinGet) y Windows Optional Features (WSL2, Windows Sandbox, Hyper-V) NUNCA se incluyen en presets Tier 0 por defecto.
    - **Detección de edición (`EditionID`):** En Windows 11 Home, avisar/bloquear limpiamente WUfB Security-Only, Windows Sandbox e Hyper-V manteniendo WSL2 disponible.
    - **`windust upgrade` atómico:** Extraer portables a `apps/<id>.new` tras verificar SHA-256 + existencia de `executable`, hacer swap con respaldo `apps/<id>.bak` y restaurar `.bak` ante bloqueo de archivo (`FileLocked`) pidiendo cerrar la app en ejecución.
    - **Mantenimiento y Drift Guard:** Todos los comandos externos usan `CREATE_NO_WINDOW` (`0x0800_0000`). El reset de caché de Windows Update renombra `SoftwareDistribution` y `catroot2` a `.bak.<timestamp>` (nunca borrado destructivo) y restaura `wuauserv`/`bits` garantizado. `Drift Guard` opera en modo solo aviso por defecto (`--auto-fix` únicamente opt-in).
11. **Ecosistema, Presets reversibles, Energía/DNS, i18n y `autounattend.xml` (v0.4):**
    - **Cero modificación de ISO/WIM, cero debilitamiento del kernel/Edge:** JAMÁS modificar, parchear ni construir imágenes ISO/WIM; JAMÁS tocar VBS, HVCI ni mitigaciones Spectre/Meltdown; JAMÁS desinstalar ni romper Microsoft Edge.
    - **Respaldo obligatorio en `AppPresetChange`:** JAMÁS sobreescribir un archivo de configuración existente del usuario sin crear antes una copia de seguridad exacta en `%LOCALAPPDATA%\WinDust\journal\backups\` (registrando `backup_path` y `existed_before` en el journal) y advertir explícitamente cuando ya existía archivo previo.
    - **Generador `autounattend.xml` seguro contra inyección XML:** Escapar estrictamente los cinco caracteres especiales XML (`&`, `<`, `>`, `"`, `'`) mediante `escape_xml_text` y validar todas las entradas (`validate_unattend_config`) antes de renderizar el XML.
    - **Energía y DNS 100% reversibles:** `PowerOps` detecta equipos con batería vía `GetSystemPowerStatus` para advertir antes de perfiles de alto consumo y guarda el GUID previo en el journal; `DnsOps` guarda el nombre de la interfaz y si usaba DHCP o DNS estáticos previos para restaurarlos exactamente en `rollback`.

## Verificación obligatoria antes de dar una tarea por terminada
En este entorno Windows (`x86_64-pc-windows-gnu`), asegurar que MinGW64 (`%LOCALAPPDATA%\WinLibs\mingw64\bin`) esté en `PATH` si `dlltool.exe` no está en el `PATH` de la sesión:
```powershell
$env:PATH = "$env:LOCALAPPDATA\WinLibs\mingw64\bin;$env:PATH"
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
