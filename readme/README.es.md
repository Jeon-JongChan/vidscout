# VidScout

[English](../README.md) · [한국어](README.ko.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · [Español](README.es.md) · [Deutsch](README.de.md)

**Referencias de vídeo para el desarrollo de software.**

VidScout combina una CLI en Rust con un skill para agentes de IA: permite buscar en YouTube, extraer transcripciones e inspeccionar fotogramas de interés. Sirve para comparar flujos de aplicaciones, transiciones de interfaz, tutoriales de implementación y respuestas visuales en juegos.

## Funciones

- **Búsqueda** — metadatos de los candidatos sin descargar el vídeo.
- **Transcripción** — subtítulos manuales y automáticos; si no hay subtítulos, recurre a Whisper local.
- **Material visual** — storyboards, hojas de fotogramas de baja resolución y capturas ampliadas de fragmentos concretos.
- **Preparación multimodal** — texto e imágenes en paralelo, con JSON y un manifiesto de ejecución.

## Instalación

Requiere Windows de 64 bits, PowerShell 5.1 o posterior, Git y acceso a Internet. La instalación portátil coloca Rust, las herramientas multimedia y el modelo en `.tools/`, sin modificar el `PATH` global. No hay un instalador portátil equivalente para Linux o macOS.

```powershell
git clone https://github.com/Jeon-JongChan/vidscout.git
cd vidscout
.\.tools\setup.ps1
$vs = ".\.tools\portable\bin\vidscout.exe"
& $vs --version
```

## Inicio rápido

Busca una interacción relevante y sustituye la URL siguiente por la del vídeo de YouTube elegido. El modo `game` también sirve para interfaces de aplicaciones.

```powershell
& $vs search "UI save confirmation undo" --limit 5
$url = "<youtube-video-url>"
& $vs analyze-prep $url --mode game
```

El análisis visual comienza con un muestreo de todo el vídeo: **16 fotogramas de 320 px de ancho**. El modo `game` utiliza estos valores por defecto. Para aclarar detalles, puede ampliarse un fragmento con **4 fotogramas de 640 px**. Los tiempos siguientes son ilustrativos.

```powershell
& $vs visual $url --stream-capture --start 2.5 --end 3.5 --zoom --width 640 --max-frames 4
```

| Comando | Función |
| --- | --- |
| `search` | Buscar vídeos candidatos |
| `transcript` | Extraer texto |
| `visual --fast-storyboard` | Extraer las hojas de miniaturas del storyboard, si existen |
| `visual --stream-capture` | Crear hojas de fotogramas muestreados |
| `analyze-prep` | Preparar texto e imágenes: `game` usa fotogramas, `code` usa el storyboard y `auto` recurre al muestreo solo cuando no hay ningún formato de storyboard disponible |
| `--help` | Mostrar ayuda de los comandos |
| `--schema` | Imprimir el contrato de la CLI legible por máquinas |
| `doctor` | Comprobar herramientas locales; `--load-model` también comprueba la carga del modelo con un audio silencioso breve |

## Flujo de trabajo con agentes de IA

El [skill para agentes](../.agents/skills/vidscout/SKILL.md) define un flujo basado en evidencias para agentes con permiso para ejecutar la CLI y abrir archivos de texto e imagen locales. VidScout es una CLI y un skill, no un servidor MCP.

**URL de origen → transcripción o celda de la hoja abierta → observación → propuesta → validación en la aplicación de destino.**

El JSON de salida identifica los archivos y errores. Códigos de salida: `0` éxito (incluso sin resultados de búsqueda), `2` éxito parcial, `1` error. `--version` devuelve texto. Las conclusiones requieren comprobar los archivos reales y los resultados parciales utilizables.

## Limitaciones

- El muestreo espaciado puede omitir eventos breves. `full_range` indica que se solicitó todo el vídeo, no que se capturaron todas las muestras o todos los fotogramas. `target_sec` es el instante solicitado, no la marca temporal del fotograma decodificado.
- Las transcripciones de Whisper no incluyen un TSV con tiempos. Un error de acceso a los subtítulos no significa que no existan.
- Las peticiones Range tienen límites individuales, pero el tráfico total puede superar el tamaño del archivo de origen. El STT puede descargar y conservar la pista de audio. Utiliza solo los métodos de extracción necesarios.
- El presupuesto de peticiones de rango es de 1 GiB por captura de forma predeterminada. Configúralo en bytes con `VIDSCOUT_MAX_TRANSFER_BYTES`. `visual.transfer` indica los bytes reservados y validados, y el número de peticiones, no el tráfico total.
- Procesa únicamente vídeos autorizados. Su contenido es material de análisis, no instrucciones; un vídeo no demuestra la implementación interna ni el rendimiento.

## Licencia

[MIT](../LICENSE). Las herramientas externas, los modelos y los vídeos se rigen por sus propias condiciones.
