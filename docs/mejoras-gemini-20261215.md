Aquí tienes una lista priorizada de **20 mejoras concretas** basadas directamente en el código actual de Muelle, ordenadas según tus prioridades:

---

### 1. Fluidez de animaciones a 165 Hz

#### 1. Coalescer `self.render()` en `on_mouse_move` mientras el dock anima
- **Archivo(s) y función(es):** `apps/dock/src/app/input.rs` (`App::on_mouse_move`), `apps/dock/src/app/lifecycle.rs` (`message_loop`, `App::tick`)
- **Qué pasa ahora y por qué es un problema:** `on_mouse_move` llama a `self.render()?` en cada `WM_MOUSEMOVE`. Con un ratón de 1000 Hz en un monitor de 165 Hz, `PeekMessageW` procesa ~6 eventos de ratón por fotograma: el dock ejecuta `magnify()`, reposiciona todos los `Visual` vía COM y actualiza miniaturas DWM 6 veces seguidas, y justo después `App::tick()` vuelve a llamar a `self.render()?` antes de `DwmFlush()`.
- **Cambio propuesto:** Si `self.is_animating()` ya es `true` (y `self.drag.is_none()`), actualiza solo `self.cursor` y `self.aim_preview()` en `on_mouse_move`, dejando que `App::tick()` haga el único `self.render()` sincronizado con VSync:
  ```rust
  if !self.is_animating() {
      self.render()?;
  }
  ```
- **Impacto esperado y riesgo:** **Fluidez / Consumo** (reduce hasta 6× el trabajo COM por fotograma con ratones de alto polling). **Riesgo:** Bajo.

#### 2. Sincronizar `GroupView` con `DwmFlush` y relajar el timer de `MultiWindowView` al asentarse
- **Archivo(s) y función(es):** `apps/dock/src/group_view.rs` (`GroupView::show`, `GroupView::update`), `apps/dock/src/multi_window_view.rs` (`MultiWindowView::show`, `MultiWindowView::update`, `MultiWindowView::rebuild`), `apps/dock/src/app/lifecycle.rs` (`App::is_animating`, `App::tick`)
- **Qué pasa ahora y por qué es un problema:**
  - `GroupView` anima su despliegue solo con `SetTimer(..., 6)` (~15,6 ms reales en Windows sin `timeBeginPeriod`, es decir ~64 Hz con tirones a 165 Hz) porque no está conectado a `DwmFlush`.
  - `MultiWindowView` sí usa `DwmFlush` al abrir, pero mantiene `SetTimer(..., 6)` activo incluso tras asentarse (`settled == true`), despertando el hilo UI constantemente solo para comprobar `LEAVE_DELAY` (el hover ya llega por `WM_MOUSEMOVE`). Además, `rebuild()` rasteriza `close_button_brush` dos veces **por cada tarjeta** en lugar de compartir 2 brushes para todas.
- **Cambio propuesto:** Añadir `GroupView::is_opening(&self)` e integrarlo en `App::is_animating()` y `App::tick()`. En ambas vistas, subir el timer a `32–50 ms` cuando la animación termine, y sacar `close_button_brush` fuera del bucle `for` en `MultiWindowView::rebuild()`.
- **Impacto esperado y riesgo:** **Fluidez / Consumo** (apertura de grupos real a 165 Hz y menos despertares en vistas previas). **Riesgo:** Bajo.

#### 3. Evitar clonado del mapa de iconos y rasterizado DirectWrite en cada paso de `AltTabView`
- **Archivo(s) y función(es):** `apps/dock/src/alt_tab.rs` (`AltTabView::update_selection`, `AltTabView::hover_point`), `apps/dock/src/app/events.rs` (`alt_tab_icons`, `alt_tab_step`, `alt_tab_hover`)
- **Qué pasa ahora y por qué es un problema:**
  - `alt_tab_hover` se dispara en cada `WM_MOUSEMOVE` y llama a `alt_tab_icons(app)`, clonando un `HashMap<String, CompositionSurfaceBrush>` completo incluso cuando el cursor no cambia de fila.
  - `update_selection` hace `RemoveAll()` y llama 2 veces a `gfx.text_brush_fitted` (creando 2 superficies Direct2D sobre `D3D_DRIVER_TYPE_WARP` en CPU) en el hilo UI en cada cambio de fila. Además, `alt_tab_icons` solo mira `app.assets`, por lo que apps dentro de un grupo del dock aparecen sin icono en Alt+Tab.
- **Cambio propuesto:** Pasar los iconos solo al crear `AltTabView` (almacenándolos en la vista e incluyendo miembros de grupos desde `app.icons`) o consultar sin clonar el `HashMap`; cachear los `LabelBrush` de cabecera por índice en `AltTabEntry` al primer uso.
- **Impacto esperado y riesgo:** **Fluidez / Estabilidad** (cero tirones al barrer el ratón o mantener `Tab` a 165 Hz y sin iconos faltantes). **Riesgo:** Bajo.

#### 4. Sacar `usage::active_providers()` del hilo de UI en `MenuBar`
- **Archivo(s) y función(es):** `apps/dock/src/menubar.rs` (`MenuBar::refresh_with_usage`), `apps/dock/src/usage.rs` (`active_providers`, `claude_process_in_use`)
- **Qué pasa ahora y por qué es un problema:** Cada `MenuBar::refresh` (incluido cada cambio de app en foco vía `set_app_name`) llama síncronamente en el hilo UI a `usage::active_providers()`, que hace `CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)` sobre todos los procesos de Windows y, si existe `claude.exe`, llama a `OpenProcess` + `QueryFullProcessImageNameW` + `EnumWindows`. Encima, `UsageMonitor::refresh` lo vuelve a ejecutar justo después.
- **Cambio propuesto:** Mantener `ActiveProviders` cacheado en `UsageMonitor` (refrescándolo en un hilo de fondo cada pocos segundos o al recibir eventos de ventana/tick) y leer solo el valor cacheado desde `MenuBar::refresh_with_usage`.
- **Impacto esperado y riesgo:** **Fluidez / Consumo** (elimina micro-tirones al cambiar entre ventanas). **Riesgo:** Bajo.

#### 5. Retener los `SpriteVisual` del monitor del sistema en `MenuBar` en lugar de reconstruir toda la barra cada 2 s
- **Archivo(s) y función(es):** `apps/dock/src/menubar.rs` (`MenuBar::monitor_tick`, `MenuBar::build`)
- **Qué pasa ahora y por qué es un problema:** Cuando `menu_bar_system_monitor` está activo, `monitor_tick` dispara `apply_look` -> `build()` cada 2 segundos, destruyendo (`RemoveAll()`) y re-rasterizando en CPU (WARP) toda la barra superior, todos los iconos de estado, la isla y su máscara, solo para cambiar 2 cifras de texto.
- **Cambio propuesto:** Retener las referencias a los `SpriteVisual` de las columnas CPU/RAM y red en `MenuBar` (igual que ya se hace con `VolumeControls` y `ProgressControls`), reemplazando solo sus brushes cuando el ancho no supere `monitor_widths`.
- **Impacto esperado y riesgo:** **Fluidez / Consumo** (elimina picos periódicos de CPU/DWM cada 2 s). **Riesgo:** Medio (requiere sincronizar las referencias al reconstruir la barra por cambios de tema/DPI).

---

### 2. Bugs y cuelgues

#### 6. Blindar `AltTabView`: evitar bloqueo global del teclado (`ACTIVE` atascado) y fallo de foco al soltar Alt
- **Archivo(s) y función(es):** `apps/dock/src/alt_tab.rs` (`keyboard_hook`, `AltTabView::show`), `apps/dock/src/app/events.rs` (`alt_tab_step`, `alt_tab_commit`), `crates/muelle-shell/src/launcher.rs` (`activate_with`)
- **Qué pasa ahora y por qué es un problema:**
  - Si se abre un diálogo UAC / `Win+L` / `Ctrl+Alt+Supr` mientras `Alt` está pulsado, o si `AltTabView::show` devuelve `Err`, `ACTIVE` nunca vuelve a `false` y el hook **traga globalmente** `1–9`, flechas, `Enter`, `Esc` y `Supr` en todo Windows.
  - Al soltar `Alt`, `alt_tab_commit` llama a `launcher::activate(&[hwnd])`. Como `AltTabView` es `WS_EX_NOACTIVATE` y el hook interceptó `Tab`, Windows puede rechazar `SetForegroundWindow` (y `activate_with` solo hace fallback a `SwitchToThisWindow` si la ventana está minimizada).
  - Además, `alt_tab_step` no cierra `app.preview` ni `app.group_view` antes de abrirse.
- **Cambio propuesto:**
  - En `keyboard_hook`, antes de consumir cualquier tecla cuando `ACTIVE == true`, comprobar si Alt sigue pulsado físicamente (`alt_down || GetAsyncKeyState(VK_MENU) < 0`); si no lo está, poner `ACTIVE = false`, postear `MSG_CANCEL` y pasar la tecla con `CallNextHookEx`.
  - En `alt_tab_step`, cerrar `preview` y `group_view`, y llamar a `set_inactive()` si `AltTabView::show` falla.
  - En `launcher::activate_with`, si `!request_focus(front)`, intentar `SwitchToThisWindow(front, true)`.
- **Impacto esperado y riesgo:** **Estabilidad** (evita perder el teclado del sistema y hace el cambio de ventana fiable al 100%). **Riesgo:** Bajo.

#### 7. Corregir el rectángulo de pantalla en `MultiWindowView::sync_windows` al cerrar una ventana
- **Archivo(s) y función(es):** `apps/dock/src/multi_window_view.rs` (`struct MultiWindowView`, `MultiWindowView::show`, `MultiWindowView::sync_windows`)
- **Qué pasa ahora y por qué es un problema:** Al cerrar una ventana con la `✕` o clic central (`remove_window` -> `sync_windows`), el código pasa `self.layout.bounds` (el rectángulo del propio popup) como argumento `screen` a `MultiWindowLayout::new(...)`. Esto recalcula `per_page` y el tamaño del panel usando el ancho del popup anterior como si fuera todo el monitor, comprimiendo o recortando las tarjetas restantes.
- **Cambio propuesto:** Guardar `screen: RECT` en `MultiWindowView` a partir de `at.screen` en `show()` y usar `self.screen` dentro de `sync_windows()`.
- **Impacto esperado y riesgo:** **Estabilidad / Diseño** (corrige el reposicionamiento roto al cerrar ventanas desde las vistas previas). **Riesgo:** Muy bajo.

#### 8. Reparar compilación y fallo de tests rotos (`Fixture::new` y `REVEAL_REFRESH_INTERVAL`)
- **Archivo(s) y función(es):** `apps/dock/src/app/visibility/tests.rs` (`Fixture::new`), `apps/dock/src/usage.rs` (`tests::reveal_refresh_requires_stale_active_data_and_respects_retry_interval`)
- **Qué pasa ahora y por qué es un problema:**
  - `Fixture::new()` en `app/visibility/tests.rs` no inicializa el nuevo campo `alt_tab: None` de `struct App`, rompiendo la compilación de `cargo test`.
  - En `usage.rs`, `REVEAL_REFRESH_INTERVAL` subió a `5 * 60` s (300 s), pero el test unitario sigue evaluando `59 s` / `61 s` / `120 s`, por lo que falla.
- **Cambio propuesto:** Añadir `alt_tab: None` en `Fixture::new()` y expresar las aserciones del test de `usage.rs` relativas a `REVEAL_REFRESH_INTERVAL` (`REVEAL_REFRESH_INTERVAL - 1s` / `+ 1s`).
- **Impacto esperado y riesgo:** **Estabilidad** (vuelve a dejar la suite de tests en verde). **Riesgo:** Nulo.

#### 9. Corregir fugas, COM faltante y sondeo permanente en `project_bar.rs`
- **Archivo(s) y función(es):** `apps/dock/src/project_bar.rs` (`run_thread`, `BarState::sync`, `wnd_proc`), `apps/dock/src/app/lifecycle.rs` (`run`)
- **Qué pasa ahora y por qué es un problema:**
  - `project_bar::start()` se lanza siempre al iniciar Muelle y ejecuta un timer de `350 ms` indefinidamente aunque `dock_style != Proyectos`.
  - `run_thread` no inicializa COM (`CoInitializeEx`), por lo que `WindowTracker::default().list()` falla al identificar apps UWP/Store (`SHGetPropertyStoreForWindow`).
  - Cada 350 ms crea un `WindowTracker::default()` nuevo (sin caché de `app_ids`) y envía hasta 3 `SendMessageTimeoutW(WM_GETICON)` por ventana.
  - `wnd_proc` maneja `WM_MOUSELEAVE` sin haber llamado nunca a `TrackMouseEvent(TME_LEAVE)` en `WM_MOUSEMOVE` (el hover se queda atascado).
  - Al cerrar el dock, no se envía `WM_QUIT` a ese hilo, así que `BarState::appbar` nunca ejecuta `ABM_REMOVE` limpiamente.
- **Cambio propuesto:** Arrancar/parar el hilo solo cuando `dock_style == Proyectos` (y cerrarlo con `WM_QUIT` al salir de `app::run`), inicializar/desinicializar COM en su hilo, llamar `TrackMouseEvent(TME_LEAVE)` en `WM_MOUSEMOVE`, conservar un `WindowTracker` + caché de iconos por `hwnd` y refrescar por notificación de `App` en vez de sondeo de 350 ms.
- **Impacto esperado y riesgo:** **Estabilidad / Consumo** (elimina el mayor gasto oculto de CPU en reposo y corrige apps UWP y AppBar colgado). **Riesgo:** Medio.

#### 10. Desacoplar el clic en la canción del panel de música del borrow de `App` y reutilizar `app.windows`
- **Archivo(s) y función(es):** `apps/dock/src/menubar.rs` (`MenuBar::click`), `apps/dock/src/app/events.rs` (`menu_bar_clicked`)
- **Qué pasa ahora y por qué es un problema:** Al pulsar sobre la canción en el panel de música, `MenuBar::click` instancia `WindowTracker::default().list()` sin caché en el hilo de UI y llama directamente a `launcher::activate(&[hwnd])` dentro de `with_app_then` (con el `RefCell` de `APP` prestado mutablemente). `launcher::activate` ejecuta `SendMessageTimeoutW(..., 100 ms)`, lo que puede despachar mensajes reentrantes y hacer que `APP.try_borrow_mut()` falle y descarte eventos.
- **Cambio propuesto:** Devolver la ventana objetivo (buscándola en `app.windows`, ya mantenido en memoria) como `Option<Outside::Activate(vec![hwnd])>` desde `menu_bar_clicked` para ejecutarla tras soltar el préstamo de `App`.
- **Impacto esperado y riesgo:** **Estabilidad / Fluidez** (clic instantáneo y sin riesgo de reentrancia en `RefCell`). **Riesgo:** Bajo.

#### 11. Balancear `CoInitializeEx`/`CoUninitialize` en `audio_devices.rs` y localizar cadenas nuevas
- **Archivo(s) y función(es):** `crates/muelle-shell/src/audio_devices.rs` (`list_output_devices`, `set_default_output_device`), `apps/dock/src/app/menus.rs` (`run_outside` -> `Outside::AudioMenu`), `apps/dock/src/strings.rs`
- **Qué pasa ahora y por qué es un problema:** `list_output_devices` y `set_default_output_device` llaman a `CoInitializeEx` sin llamar nunca a `CoUninitialize`. Incluso cuando COM ya está inicializado en el hilo STA (`S_FALSE`), Win32 incrementa el contador de referencias y exige emparejarlo con `CoUninitialize`. Además, `"Configuración de sonido…"` (y textos en `alt_tab.rs` / `project_bar.rs`) están fijos en español en vez de usar `strings::text()`.
- **Cambio propuesto:** Usar un guard RAII local (si `hr.is_ok()` -> `CoUninitialize()` en `Drop`), envolver el puntero `IPolicyConfig` en un guard para garantizar `release`, y mover los literales a `apps/dock/src/strings/`.
- **Impacto esperado y riesgo:** **Estabilidad / Diseño** (elimina fuga de contador COM y respeta los 8 idiomas). **Riesgo:** Bajo.

#### 12. Retirar `WH_MOUSE_LL` del hilo principal de UI en `MenuBar`
- **Archivo(s) y función(es):** `apps/dock/src/menubar.rs` (`MenuBar::sync_outside_click_hook`, `outside_click_proc`)
- **Qué pasa ahora y por qué es un problema:** Mientras un panel (Música, Uso IA o Bluetooth) está abierto, `SetWindowsHookExW(WH_MOUSE_LL, ...)` procesa **todos los eventos de ratón del sistema** en el hilo principal de UI de Muelle. Cualquier pausa breve en la UI (p. ej., abrir `AudioMenu` o rasterizar en WARP) congela el cursor en todo Windows y provoca que el sistema desenganche el hook silenciosamente.
- **Cambio propuesto:** Sustituir el hook global por detección de clic exterior mediante `GetAsyncKeyState` en `POINTER_TIMER` (exactamente igual que ya hacen `MultiWindowView::tick` y `GroupView::tick`), o mover `WH_MOUSE_LL` a un hilo dedicado sin bloqueos.
- **Impacto esperado y riesgo:** **Estabilidad / Fluidez** (cero congelamientos del cursor del sistema). **Riesgo:** Bajo.

#### 13. Poner timeout al subproceso `--usage-worker` y acotar `fetch_antigravity`
- **Archivo(s) y función(es):** `apps/dock/src/usage.rs` (`fetch_in_child`, `fetch_antigravity`)
- **Qué pasa ahora y por qué es un problema:** A diferencia de `weather.rs::run_child` (que mata el hijo a los 15 s), `usage.rs::fetch_in_child` usa `Command::output()` sin timeout. Si el hijo se bloquea en red o `fetch_antigravity` prueba hasta 8 ficheros × 2 esquemas × 3 métodos × 700 ms (~33 s), `Monitor.running` queda atascado en `true` y el refresco manual deja de responder.
- **Cambio propuesto:** Reutilizar `WorkerJob` + `WaitForSingleObject` con un límite de 15–20 s y `child.kill()` en `fetch_in_child`, y fijar un presupuesto máximo total de ~2 s para el bucle de `fetch_antigravity`.
- **Impacto esperado y riesgo:** **Estabilidad** (evita hilos huérfanos y refrescos bloqueados). **Riesgo:** Bajo.

#### 14. Comprobar `status_shown()` en `MenuBar::action_anchor` para el modo *zoned* (Ghost + Bare)
- **Archivo(s) y función(es):** `apps/dock/src/menubar.rs` (`MenuBar::action_anchor`, `MenuBar::sound_switcher_anchor`, `MenuBar::input_switcher_anchor`)
- **Qué pasa ahora y por qué es un problema:** `app/events.rs::menu_bar_clicked` consulta `input_switcher_anchor` y `sound_switcher_anchor` antes de `bar.click()`, pero `action_anchor` solo inspecciona `self.zones` sin comprobar `self.status_shown()`. Cuando el lateral derecho está oculto en modo `zoned`, las zonas conservadas del último `build()` pueden disparar menús fantasmas.
- **Cambio propuesto:** Añadir `if !self.status_shown() { return None; }` al principio de `MenuBar::action_anchor`.
- **Impacto esperado y riesgo:** **Estabilidad** (evita aperturas accidentales de menús de audio/teclado). **Riesgo:** Nulo.

---

### 3. Consumo de CPU/RAM en reposo

#### 15. Hacer adaptativo el sondeo de `EdgeWatch` y evitar bloquear el mutex con el ratón quieto
- **Archivo(s) y función(es):** `apps/dock/src/edge_watch.rs` (`EdgeWatch::start`, `sample_cursor`, `SAMPLE_MS`)
- **Qué pasa ahora y por qué es un problema:** Cuando la auto-ocultación o la barra fantasma están activas, el hilo `muelle-edge` despierta cada `80 ms` (12,5 veces/segundo) continuamente, llamando a `GetCursorPos` y bloqueando el `Mutex<Edges>` aunque el usuario lleve minutos sin mover el ratón o esté en el centro de la pantalla.
- **Cambio propuesto:** Guardar el último `POINT` en una variable local del hilo de `muelle-edge` para saltarse `EDGES.try_lock()` cuando el cursor no cambió, y espaciar el timer a `200–250 ms` cuando lleve >2 s inmóvil o lejos de cualquier borde (>64 px), bajándolo a `60–80 ms` en cuanto el puntero se acerque a un borde.
- **Impacto esperado y riesgo:** **Consumo** (reduce ~65% los despertares en reposo y mejora los estados C-state en portátiles). **Riesgo:** Bajo.

---

### 4. Diseño propio, moderno y nativo de Windows 11 (sin imitar macOS)

#### 16. Migrar `project_bar.rs` de GDI a `Gfx` (DirectComposition + DirectWrite + Acrylic)
- **Archivo(s) y función(es):** `apps/dock/src/project_bar.rs` (`create_window`, `BarState::paint`), `apps/dock/src/gfx.rs`
- **Qué pasa ahora y por qué es un problema:** La barra de proyectos dibuja con GDI (`RoundRect`, `Ellipse`, `DrawTextW`) sobre un fondo plano opaco y usa emojis (`"⊞"`, `"⚡"`). Los círculos y esquinas salen dentados y visualmente no encaja con el acabado nítido de `AltTabView` y `MenuBar`.
- **Cambio propuesto:** Crear la ventana con `WS_EX_NOREDIRECTIONBITMAP` + `DWMWA_USE_HOSTBACKDROPBRUSH` (o `DWMWA_SYSTEMBACKDROP_TYPE` Acrylic/Mica), renderizar la UI sobre `Gfx` con `Segoe UI Variable` y glifos de `Segoe Fluent Icons` (`gfx.glyph_brush`), y usar pestañas suaves con borde hairline de 1 px.
- **Impacto esperado y riesgo:** **Diseño / Fluidez** (coherencia visual total con Windows 11 y bordes perfectamente antialiaseados a cualquier DPI). **Riesgo:** Medio.

#### 17. Identidad Fluent real en Dock (`Filo`) y `AltTabView`: acento de Windows, estado de foco, miniatura centrada y microinteracciones
- **Archivo(s) y función(es):** `apps/dock/src/scene.rs` (`Theme::for_dock`, `Scene::build`, `Scene::apply`, `FILO_ACCENT`), `apps/dock/src/alt_tab.rs` (`AltTabView::build_tree`, `AltTabView::update_selection`), `apps/dock/src/thumbnails.rs` (`place_preview`), `apps/dock/src/gfx.rs` (`close_button_brush`)
- **Qué pasa ahora y por qué es un problema:**
  - `Filo` y `AltTabView` usan un índigo fijo (`rgba(110, 116, 242)`), `scene.rs` no distingue entre app abierta y app actualmente enfocada, y `close_button_brush` dibuja un círculo rojo tipo semáforo de macOS.
  - En `AltTabView`, `thumbnails.place_preview` pega la vista previa al **borde inferior** del recuadro (`slot.bottom - h`), dejando huecos asimétricos en ventanas panorámicas, y el resaltado de la fila seleccionada salta de golpe.
- **Cambio propuesto:**
  - Alimentar el acento de `Filo` y `AltTabView` desde `muelle_shell::system::accent_color()` (con fallback al índigo).
  - En `scene.rs`, añadir estado `focused: bool` por slot para diferenciar la píldora indicadora (16 px en acento para la app activa vs 6 px neutra para apps abiertas) y mostrar una placa trasera Fluent sutil (`rgba(255,255,255,14)`) en hover.
  - Cambiar `close_button_brush` a un botón cuadrado redondeado Fluent (`radius = 6 px`) neutro en reposo y rojo Windows (`#C42B1C`) en hover.
  - Añadir `Thumbnails::place_preview_centered` para `AltTabView` y animar `highlight.Offset` con una `Vector3KeyFrameAnimation` de `90 ms` (`CubicBezier`) en el compositor.
- **Impacto esperado y riesgo:** **Diseño / Fluidez** (aspecto 100% Windows 11 moderno y propio, alejado de un clon de macOS). **Riesgo:** Bajo.

#### 18. Evolucionar el "notch" estilo iPhone de `MenuBar` hacia cápsulas Fluent con grupo unificado de Centro de Control
- **Archivo(s) y función(es):** `apps/dock/src/menubar.rs` (`MenuBar::build`, `island_surface`, `bubble_surface`), `apps/dock/src/gfx.rs` (`island_mask`)
- **Qué pasa ahora y por qué es un problema:** El estilo por defecto (`IslandStyle::Notch`) imita la muesca negra de macOS/iOS, y los iconos de estado derechos flotan sueltos con espaciado uniforme sin jerarquía de controles.
- **Cambio propuesto:** Refinar un estilo Fluent nativo con cápsulas flotantes de esquinas de `8–10 px`, borde hairline `1 px` (`rgba(255,255,255,22)` / `rgba(0,0,0,18)`), y agrupar Red + Volumen + Batería dentro de una misma píldora interactiva con hover sutil (al estilo de la bandeja moderna de Windows 11), manteniendo clics individuales por icono.
- **Impacto esperado y riesgo:** **Diseño** (barra superior con personalidad propia integrada con Windows 11). **Riesgo:** Bajo.

---

### 5. Ideas nuevas útiles para el usuario

#### 19. Mostrar barras de progreso de Windows (`ITaskbarList3`) sobre los iconos del Dock
- **Archivo(s) y función(es):** `crates/muelle-shell/src/taskband.rs` (`CALLS`), `apps/dock/src/overlays.rs` (`taskband_proc`), `apps/dock/src/scene.rs` (`Scene::apply`)
- **Qué pasa ahora y por qué es un problema:** `overlays.rs::taskband_proc` ya intercepta todos los mensajes `ITaskbarList3` enviados por las apps (`taskband::CALLS`), pero solo aprovecha `SET_OVERLAY_ICON` y descarta los mensajes de progreso (`SetProgressValue` / `SetProgressState`) de navegadores, copias de archivos del Explorador o compilaciones.
- **Cambio propuesto:** Registrar el porcentaje (0..=100) y estado (normal/pausa/error) por `hwnd` en `overlays.rs` (siguiendo el mismo patrón que `images`) y renderizar en `scene.rs` una barra fina de `3 px` con esquinas redondeadas en la base del icono (verde/acento, ámbar en pausa, rojo en error).
- **Impacto esperado y riesgo:** **Diseño / Utilidad** (recupera una de las funciones más prácticas de la barra de Windows con coste casi cero). **Riesgo:** Bajo (requiere verificar los códigos `WM_USER + N` de progreso en la build de Windows 11 objetivo).

#### 20. Volumen con la rueda del ratón en `MenuBar`, cierre encadenado en `AltTabView` y cuentas de IA configurables
- **Archivo(s) y función(es):** `apps/dock/src/menubar.rs` (`bar_proc` -> `WM_MOUSEWHEEL`), `apps/dock/src/alt_tab.rs` (`AltTabView`), `apps/dock/src/app/events.rs` (`alt_tab_close`), `apps/dock/src/usage.rs` (`fetch_claude`), `crates/muelle-config/src/lib.rs` (`Config`)
- **Qué pasa ahora y por qué es un problema:**
  - Girar la rueda sobre el icono de volumen en `MenuBar` no hace nada (`WM_MOUSEWHEEL` solo atiende `scroll_usage_at`).
  - Pulsar `Supr` o clic central en `AltTabView` cierra la ventana y destruye el switcher entero, obligando a reabrir Alt+Tab para cerrar varias ventanas.
  - `usage.rs::fetch_claude` tiene la segunda cuenta hardcodeada a `.claude-z01p` con etiquetas fijas `"CL"`/`"CZ"`.
- **Cambio propuesto:**
  - En `menubar.rs::bar_proc` (`WM_MOUSEWHEEL`), si el cursor está sobre `Action::Sound` (y `status_shown()`), subir/bajar el volumen en pasos de `±4%` directamente vía `self.audio.set_percent`.
  - Añadir `AltTabView::remove_selected` para quitar la ventana cerrada y mantener el switcher abierto sobre la siguiente (cerrándolo solo si queda vacío).
  - Exponer `claude_accounts` en `muelle_config::Config` (lista opcional de `{ label, config_dir }`) para soportar N cuentas sin tocar el binario.
- **Impacto esperado y riesgo:** **Utilidad / Diseño** (mejora notable en el flujo diario). **Riesgo:** Bajo.