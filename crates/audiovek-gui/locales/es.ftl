# AudioVek: español.
#
# Traduce los mensajes de en.ftl (el idioma de origen); ver
# CONTRIBUTING.md, "Translating the GUI".

## Ventana, barra de título y menú principal

page-overview-subtitle = Panel de control y ajustes
page-mybose-title = Mis dispositivos Bose
page-mybose-subtitle = Dispositivos Bose emparejados con esta computadora
header-back = Volver al dispositivo
header-theme = Cambiar tema claro / oscuro
header-menu = Menú principal
menu-refresh = Actualizar información
menu-mybose = Mis dispositivos Bose
menu-experimental = Funciones experimentales
menu-about = Acerca de AudioVek
menu-quit = Salir
about-comments =
    Control de auriculares y altavoces Bose sobre RFCOMM Bluetooth en Linux.
    Motor de protocolo: audiovek v{ $version }
    Bose es una marca registrada de Bose Corporation. AudioVek no está afiliado ni respaldado por Bose.

## Menú de dispositivos (arriba a la izquierda)

device-button-connecting = Conectando…
device-button-none = Sin dispositivo
device-menu-title = Dispositivos Bose emparejados
device-menu-empty = Ningún dispositivo Bose emparejado con esta computadora
device-menu-connected = { $address } · Conectado
device-menu-disconnected = { $address } · Sin conexión
device-menu-manage = Gestionar dispositivos…
bluez-down-title = BlueZ no responde
bluez-down-subtitle = No se pudo leer la lista de dispositivos emparejados

## Diálogos

dialog-cancel = Cancelar
dialog-save = Guardar
rename-title = Renombrar dispositivo
rename-body = Introduce el nuevo nombre Bluetooth del dispositivo (máximo 31 bytes):
rename-counter = { $length } / 31 bytes
forget-title = ¿Olvidar dispositivo?
forget-body = ¿Eliminar “{ $name }” ({ $address }) de la memoria del dispositivo Bose? Tendrás que volver a emparejarlo a mano.
forget-confirm = Olvidar

## Tarjeta del dispositivo

hero-connecting = Conectando a { $name }…
hero-lost = { $name } no responde
hero-lost-detail = Está apagado o fuera de alcance. La ventana se vuelve a conectar cuando regrese.
device-busy = Esperando al dispositivo…
command-failed = { $what }: no funcionó ({ $error })
hero-failed = No se pudo conectar
hero-failed-unreachable = Está apagado o fuera de alcance.
hero-failed-no-answer = Aceptó la conexión, pero no contesta. Comprueba que siga encendido, o apágalo y vuelve a encenderlo.
hero-failed-busy = Esta computadora ya tiene una conexión con él, abierta o a medio cerrar. Cierra cualquier otro programa que lo use, comprueba que esté encendido y vuelve a intentarlo en medio minuto.
hero-no-sessions-left = No se conectó: la próxima sesión apagaría la bocina, y entonces necesitaría su cargador para encender.
hero-none = Ningún dispositivo conectado
hero-pick = Elige un dispositivo para controlarlo
hero-rename = Renombrar dispositivo
hero-via-bd-addr = Conectado vía RFCOMM · BD_ADDR: { $address }
hero-via-mac = Conectado vía RFCOMM · MAC: { $address }
status-connected = ● Conectado
status-connecting = ○ Conectando…
status-disconnected = ○ Desconectado

## Audio y reproducción

group-audio = Audio y reproducción
audio-row-title = Audio en esta computadora
audio-unknown = No emparejado con esta computadora
audio-disconnected = Sin conexión de audio con esta computadora
audio-without-audio = Conectado, pero sin audio funcional desde esta computadora
audio-idle = Audio listo (en pausa)
audio-playing = Reproduciendo audio de esta computadora
audio-reconnect-hint = Conectado, pero sin audio funcional desde esta computadora. Si esperas sonido de aquí, desconecta el dispositivo y vuelve a conectarlo desde esta computadora: cuando el dispositivo inicia la conexión, BlueZ puede no abrir el audio.
media-title = Reproducción
media-subtitle = Pausa, reanuda o cambia de pista
media-previous = Pista anterior
media-play = Reproducir
media-pause = Pausar
media-next = Pista siguiente
media-nothing = No suena nada
media-paused = En pausa
media-unknown = Sonando o en pausa (la fuente no lo ha dicho)
media-playing-unknown = Sonando (la fuente no envía datos de la pista)
media-play-pause-locked = Reproduce o pausa desde los audífonos o el teléfono: en estos audífonos esta tecla no llega a todas las fuentes
volume-title = Volumen del dispositivo
volume-subtitle = Volumen de la fuente que suena (0 a { $max })
volume-unknown = Sin volumen del dispositivo por ahora
volume-value = { $level } / { $max } ({ $percent }%)
avrcp-player-title = El volumen del dispositivo no llega a este equipo
avrcp-player-stopped = Este equipo reproduce en el dispositivo, pero ningún reproductor de este equipo está registrado en Bluetooth (mpris-proxy no corre): los botones del dispositivo, y su volumen cambiado desde otra app, no cambian el volumen de este equipo. El control deslizante de arriba sí funciona.
avrcp-player-missing = Este equipo reproduce en el dispositivo, pero ningún reproductor de este equipo está registrado en Bluetooth: los botones del dispositivo no cambian el volumen de este equipo. Instala mpris-proxy de BlueZ (en bluez-utils o bluez, según la distribución) y arráncalo. El control deslizante de arriba sí funciona.
avrcp-player-starting = Iniciando mpris-proxy…
avrcp-player-enable = Iniciar mpris-proxy
avrcp-player-enable-title = ¿Iniciar mpris-proxy?
avrcp-player-enable-body = Esto inicia el servicio de usuario mpris-proxy de BlueZ ahora y en cada inicio de sesión (systemctl --user enable --now mpris-proxy.service). Registra los reproductores de este equipo en Bluetooth, para que el volumen del dispositivo y sus botones de reproducir y pausar les lleguen.

## Perfiles y modo silencioso (productos con niveles de cancelación de ruido)

group-profiles = Perfiles
profile-focus = Concentración
profile-travel = Viaje
profile-home = Casa
profile-quiet = Silencio
profile-noise = Cancelación de ruido: { $level }
profile-voice-on = Con indicaciones de voz
profile-voice-off = Sin indicaciones de voz
profile-auto-off = Apagado automático: { $time }
quiet-mode-title = Modo silencioso
quiet-mode-subtitle = Usa los ajustes del perfil { $profile }. Al desactivarlo, vuelven los que tenías antes.
quiet-mode-unavailable = No disponible: la aplicación no pudo leer los tres ajustes de los auriculares, así que no podría devolverlos.

## Control del auricular

group-experimental = Experimental
experimental-description = Nadie ha probado todavía estas funciones en este producto. Puede que no hagan nada o que el dispositivo las rechace. Desactívalas en el menú.
experimental-title = { $title } (experimental)
group-headset = Control del auricular
anc-title = Cancelación activa de ruido (ANC)
anc-subtitle = Cuánto se atenúa el sonido exterior
level-off = Desactivado
level-low = Bajo
level-medium = Medio
level-high = Alto
self-voice-title = Voz propia
self-voice-subtitle = Escucha tu propia voz con naturalidad durante llamadas
shortcut-title = Atajo
shortcut-subtitle = Qué hace una pulsación larga en el auricular derecho
shortcut-subtitle-action-button = Qué hace el botón de acción del auricular izquierdo
shortcut-assistant = Asistente de voz
shortcut-noise-cancelling = Cancelación de ruido
shortcut-battery = Nivel de batería
shortcut-spotify = Spotify Tap
shortcut-wake-word = Palabra de activación
shortcut-immersive = Audio inmersivo
shortcut-off = Desactivado

## Indicaciones de voz

group-voice = Voz e indicaciones
voice-prompts-title = Indicaciones de voz
voice-prompts-subtitle = Anuncios hablados de estado y batería
prompt-language-title = Idioma de las indicaciones
prompt-language-subtitle = Idioma de las indicaciones de voz
prompt-language-unknown = Desconocido ({ $code })

## Energía

group-power = Energía y batería
auto-off-title = Apagado automático
auto-off-subtitle = Apaga el dispositivo tras un tiempo sin uso para ahorrar batería
auto-off-never = Nunca
auto-off-minutes = { $minutes } min

## Fuentes emparejadas con el dispositivo Bose (multipunto)

group-multipoint = Fuentes emparejadas con el Bose (multipunto)
pairing-title = Visible para emparejar
pairing-subtitle = Permite a otros teléfonos o computadoras descubrir este Bose
sources-empty = No hay otros dispositivos emparejados
sources-empty-hint = Activa “Visible para emparejar” para conectar equipos nuevos
source-this = Esta computadora
source-active-audio = Audio activo
source-unnamed = Dispositivo { $address }
action-connect = Conectar
action-disconnect = Desconectar
action-forget = Olvidar dispositivo

## Información del dispositivo

group-info = Información del dispositivo
info-device-id = Identificador de hardware
info-bd-addr = Dirección Bluetooth física (BD_ADDR)
info-bd-addr-subtitle = Dirección MAC de hardware del módulo Bose
info-firmware = Versión de firmware
info-serial = Número de serie
info-serial-show = Mostrar número de serie
info-serial-hide = Ocultar número de serie
group-advanced = Avanzado
info-versions = Versiones

## Sin conexión, sin dispositivos emparejados, página Mis dispositivos

pairing-steps =
    1. Pon el dispositivo Bose en modo de emparejamiento: mantén pulsado su botón de Bluetooth hasta que la luz parpadee en azul.
    2. Emparéjalo desde la configuración de Bluetooth del escritorio (o con bluetoothctl).
    3. Aparecerá aquí y en el menú de dispositivos.
no-devices-title = Ningún dispositivo Bose emparejado
no-devices-body = Esta computadora no tiene ningún dispositivo Bose emparejado.
no-devices-again = Buscar de nuevo
device-connected = Conectado
device-not-connected = Sin conexión
device-in-use = En uso
action-use = Usar
action-connecting = Conectando…
connect-group-title = Conéctate a un dispositivo
connect-group-description = Elige uno de los dispositivos Bose emparejados con esta computadora.
mybose-group-title = Dispositivos Bose emparejados con esta computadora
mybose-reload = Leer de nuevo la lista de BlueZ
mybose-pair-title = Emparejar un dispositivo nuevo

## Notificaciones del escritorio e icono de la bandeja

notify-battery-critical = Batería crítica: último 5 %. Conecta el cargador ya.
notify-battery-low = Batería baja: conecta el cargador pronto.
notify-battery-threshold = La batería bajó del umbral.
tray-battery = AudioVek ({ $percent }%)
tray-battery-low = AudioVek: batería baja

# Party mode (SoundLink Color II)
group-party = Modo fiesta
party-description = Dos SoundLink Color II tocan la misma música: esta bocina la recibe y la reenvía a la otra.
party-title = Segunda bocina
party-other-speaker = la otra bocina
party-mode-unknown = Desconocido: la bocina no respondió
party-mode-off = Sin unir a otra bocina
party-mode-party = Fiesta: esta bocina y { $peer } tocan la misma música
party-mode-stereo = Estéreo: esta bocina toca el canal izquierdo y { $peer } el derecho
party-choice-party = Fiesta
party-choice-stereo = Estéreo
party-join = Unir con…
party-leave = Separar
party-leave-unknown = Une la otra bocina desde esta aplicación para poder separarla aquí
party-busy = Esperando a la bocina…
party-error = La bocina no lo hizo
party-no-places = Según su cuenta de sesiones, { $name } ({ $address }) no tiene suficientes lugares libres para la unión además de los de la conexión de control: la unión podría apagarla. Conéctate a ella aquí y empieza su cuenta desde cero (“Reiniciar”); después inténtalo de nuevo.
party-lockup-title = Estas bocinas se bloquean a veces
party-lockup-body = En modo fiesta una SoundLink Color II a veces deja de responder, también con un teléfono y la aplicación de Bose. Apágala y vuelve a encenderla.
party-volume-title = Volumen
party-volume-body = El volumen que pones desde esta aplicación cambia las dos bocinas. Los botones de volumen de esta bocina solo cambian esta bocina, y los de la otra bocina no hacen nada.
party-peer-use-title = ¿Romper la fiesta?
party-peer-use-body = { $name } se unió a otra bocina desde esta aplicación y puede seguir en la fiesta. Controlarla desde aquí rompe la fiesta: la otra bocina pierde sus enlaces. Controla el volumen desde la bocina que recibe la música.
party-peer-use-confirm = Usarla de todos modos
party-rate-title = Enlace de audio desde este equipo
party-rate-ok = SBC a { $rate } kHz, como lo necesita el modo fiesta
party-rate-wrong = SBC a { $rate } kHz: con esta frecuencia el modo fiesta bloqueó las bocinas; necesita 44.1 kHz. Apaga y enciende la bocina y deja que se conecte sola, o haz que este equipo use 44.1 kHz.
party-rate-reconnect = SBC a { $rate } kHz: este equipo ya usa 44.1 kHz para los enlaces nuevos. Desconecta la bocina y vuelve a conectarla.
party-rate-fix = Usar 44.1 kHz
party-rate-fix-title = ¿Usar 44.1 kHz para el audio Bluetooth?
party-rate-fix-body = Esto escribe un ajuste de WirePlumber para que los enlaces de audio Bluetooth que abre este equipo usen 44.1 kHz en lugar de 48 kHz, para todos los dispositivos Bluetooth, y reinicia WirePlumber: el sonido se detiene un momento.
party-join-title = Unir otra bocina
party-join-body = Las dos bocinas deben estar encendidas. Elige la otra bocina (no un teléfono ni un equipo: la bocina intenta conectarse a él como bocina) y el dispositivo que toca la música.

    Antes de unir, pon la otra bocina en modo de emparejamiento (mantén pulsado su botón de Bluetooth hasta que la luz parpadee en azul) y desconéctala de este equipo y de cualquier teléfono. En las pruebas las uniones con la otra bocina así funcionaron casi siempre; las dos veces que no estaba en modo de emparejamiento, la bocina en uso se bloqueó.
party-join-no-peer = Primero vincula la otra SoundLink Color II con este equipo, para conocer aquí su dirección.
party-join-no-source = No hay ninguna fuente de música conectada a esta bocina. Conecta primero el audio de este equipo o un teléfono.
party-join-peer = Otra bocina
party-join-source = Música desde
party-join-confirm = Unir
party-source-this = Este equipo
party-source-this-inline = este equipo
party-wait-title = Esperando un minuto de silencio
party-wait-checking = Revisando el audio de este equipo…
party-wait-counting = Uniendo en { $seconds } s.
party-wait-playing = Este equipo está enviando audio a la bocina: páusalo. La cuenta regresiva vuelve a empezar cuando se detenga.
party-wait-no-link = Este equipo no tiene enlace de audio con la bocina. Vuelve a conectarla, o cancela y elige otra fuente.
party-wait-paused = En pausa en este equipo: { $music }.
party-wait-join-now = Unir ya
party-wait-hint = Las bocinas se bloquearon al unirlas mientras este equipo enviaba audio, o menos de un minuto después de que se detuvo. "Unir ya" se salta la espera con ese riesgo.
party-swap = Cambiar izq./der.
party-swap-unknown = Une las bocinas desde esta aplicación, con este equipo o un teléfono como fuente, para poder cambiarlas aquí
party-swap-title = ¿Cambiar izquierda y derecha?
party-swap-body = { $peer } tocará el canal izquierdo y { $this } el derecho. AudioVek separa las bocinas, pasa a { $peer } la música de { $source } y el control de esta aplicación, espera un minuto sin audio y las vuelve a unir en estéreo. Tarda unos tres minutos, sin música.
party-swap-phone = El teléfono debe estar vinculado con las dos bocinas.
party-swap-confirm = Cambiar
party-swap-progress-title = Cambiando izquierda y derecha
party-swap-leaving = Separando las bocinas…
party-swap-moving = Pasando la música de { $source } y el control a { $peer }…
party-swap-quiet = Esperando un minuto sin audio: faltan { $seconds } s. No pongas música.
party-swap-joining = Uniendo { $this } a { $peer }…
party-swap-settling = Estéreo en { $seconds } s.
party-swap-stereo = Pasando a estéreo…
party-swap-hint = Por qué el minuto sin audio: unidas mientras suena música, o menos de un minuto después de que se detiene, las bocinas se bloquean.
party-swap-hide = Ocultar

# Audio modes (QC Ultra, QuietComfort Headphones (2nd Gen))
group-modes = Modos de audio
modes-new = Modo nuevo
modes-full = Todos los espacios están en uso: borra un modo primero
modes-edit = Cambiar { $name }
modes-delete = Borrar { $name }
modes-delete-in-use = Cambia a otro modo para poder borrar este
modes-favorites-help = El botón de los auriculares solo pasa por los modos favoritos, los que tienen estrella.
modes-favorite-add = Marcar { $name } como favorito
modes-favorite-remove = Quitar { $name } de los favoritos
modes-favorite-required = Al menos dos modos tienen que seguir siendo favoritos
modes-delete-required-favorite = Al menos dos modos tienen que seguir siendo favoritos: marca otro como favorito para poder borrar este
modes-noise = Cancelación de ruido { $level } de 10
modes-immersive-still = audio inmersivo: fijo
modes-immersive-motion = audio inmersivo: movimiento
modes-wind = bloqueo de viento
modes-error = Los auriculares no lo hicieron
modes-new-title = Modo de audio nuevo
modes-edit-title = Cambiar modo de audio
modes-name = Nombre
modes-name-empty = Ponle un nombre al modo.
modes-name-long = El nombre es demasiado largo (máximo 31 bytes).
modes-name-reserved = Los auriculares usan este nombre para los espacios libres.
modes-name-taken = Otro modo ya tiene este nombre.
modes-noise-title = Cancelación de ruido
modes-noise-subtitle = 0 deja pasar los sonidos de alrededor, 10 es la más fuerte
modes-immersive-title = Audio inmersivo
modes-immersive-off = Apagado
modes-choice-still = Fijo: el sonido se queda frente a ti
modes-choice-motion = Movimiento: el sonido sigue tu cabeza
modes-wind-title = Bloqueo de viento
modes-wind-subtitle = Solo con la cancelación de ruido en 10
modes-delete-title = ¿Borrar modo de audio?
modes-delete-body = “{ $name }” se borra de los auriculares.
modes-delete-confirm = Borrar

# Session count (SoundLink Color II)
sessions-title = Cuenta de sesiones
sessions-legend = Esta bocina se apaga sola tras unas 9 sesiones: una cada vez que esta app, un comando de audiovek o la app Bose Connect del teléfono abren sus controles. Su botón de encendido no reinicia la cuenta.
sessions-left = { $left ->
    [one] Queda como máximo 1 sesión
   *[other] Quedan como máximo { $left } sesiones
}
sessions-none-left = No quedan sesiones: la próxima la apaga
sessions-places = Estimación: { $used } de { $places } lugares usados, { $open ->
    [one] 1 ocupado por un canal abierto
   *[other] { $open } ocupados por canales abiertos
}.
sessions-reset-title = Empezar la cuenta desde cero
sessions-reset-subtitle = Abre sesiones hasta que la bocina se apague sola; después necesita su cargador para encender.
sessions-reset-button = Reiniciar
sessions-no-folder = No hay ninguna carpeta donde guardar la cuenta, así que la cuenta no puede empezar desde cero.
sessions-folder-not-shared = La carpeta donde se guarda la cuenta no está compartida con esta app de Flatpak, así que la cuenta no puede empezar desde cero.
sessions-folder-read-only = Esta app de Flatpak solo puede leer la carpeta donde se guarda la cuenta, así que la cuenta no puede empezar desde cero.
sessions-not-writable = La cuenta no se puede guardar, así que no puede empezar desde cero: { $error }
sessions-reset-dialog-title = ¿Reiniciar la cuenta de sesiones?
sessions-reset-dialog-body = AudioVek abre sesiones en “{ $name }” hasta que se apague sola (se rinde tras { $max }), para que su cuenta empiece desde cero. Después hay que ponerla a cargar y encenderla con su botón. Tarda unos minutos.
sessions-reset-confirm = Reiniciar
sessions-progress-title = Reiniciando la cuenta de sesiones
sessions-progress-starting = Cerrando la conexión de esta ventana y abriendo la primera sesión…
sessions-progress-running = { $sessions ->
    [one] 1 sesión ha llegado a la bocina. Se apaga sola en la última.
   *[other] { $sessions } sesiones han llegado a la bocina. Se apaga sola en la última.
}
sessions-progress-waiting = { $sessions ->
    [0] Ninguna apertura ha llegado a la bocina todavía; reintentando…
    [one] La última apertura no llegó a la bocina; reintentando… (1 sesión hasta ahora)
   *[other] La última apertura no llegó a la bocina; reintentando… ({ $sessions } sesiones hasta ahora)
}
sessions-progress-stop = Detener
sessions-progress-stopping = Deteniendo…
sessions-progress-close = Cerrar
sessions-end = { $left ->
    [one] La bocina se apagó sola: le quedaba 1 sesión.
   *[other] La bocina se apagó sola: le quedaban { $left } sesiones.
}
sessions-end-predicted = La cuenta de aquí decía como máximo { $predicted }.
sessions-end-charge = Ponla a cargar y enciéndela con su botón: su cuenta empieza desde cero, con { $max } sesiones como máximo.
sessions-end-not-saved = La cuenta no se pudo guardar, así que aquí no empieza desde cero y puede seguir diciendo que no quedan sesiones. Pon la bocina a cargar y enciéndela con su botón.
sessions-failed-not-answering = La bocina nunca respondió: ¿está encendida y al alcance?
sessions-failed-still-connected = Nada llegó a la bocina en varios minutos, y aun así Bluetooth la reporta conectada.
sessions-failed-still-on = La bocina seguía encendida tras { $max } sesiones.
sessions-failed-stopped = Detenido.
sessions-failed-not-started = El reinicio no empezó: no se abrió ninguna sesión.
sessions-failed-other = El reinicio falló: { $error }
sessions-failed-count-kept = La cuenta guardó cada sesión que corrió.
sessions-connect-anyway = Conectar de todos modos
sessions-connect-anyway-tooltip = Abre la sesión que probablemente apagará la bocina.
