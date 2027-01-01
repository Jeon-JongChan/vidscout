# VidScout

[English](../README.md) · [한국어](README.ko.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · [Español](README.es.md) · [Deutsch](README.de.md)

**Videoreferenzen für die Softwareentwicklung.**

VidScout verbindet eine Rust-CLI mit einem Skill für KI-Agenten: YouTube durchsuchen, Transkripte extrahieren und gezielt Einzelbilder sichten. Geeignet zum Vergleich von Anwendungsabläufen, UI-Übergängen, Implementierungsanleitungen und Rückmeldungen in Spielen.

## Funktionen

- **Suche** — Metadaten von Videokandidaten ohne Videodownload.
- **Transkripte** — manuelle und automatische Untertitel; fehlen diese, lokaler Whisper als Fallback.
- **Bildmaterial** — Storyboards, niedrig aufgelöste Bildtafeln und gezielte Detailaufnahmen.
- **Multimodale Aufbereitung** — Text und Bilder parallel, mit JSON und einem Manifest pro Durchlauf.

## Installation

Vorausgesetzt werden 64-Bit-Windows, PowerShell ab Version 5.1, Git und eine Internetverbindung. Das portable Setup installiert Rust, die benötigten Medienwerkzeuge und das Modell unter `.tools/`, ohne den globalen `PATH` zu ändern. Linux und macOS haben hier kein gleichwertiges portables Setup.

```powershell
git clone https://github.com/Jeon-JongChan/vidscout.git
cd vidscout
.\.tools\setup.ps1
$vs = ".\.tools\portable\bin\vidscout.exe"
& $vs --version
```

## Schnellstart

Suche nach einer relevanten Interaktion und ersetze die folgende URL durch die des ausgewählten YouTube-Videos. Der Modus `game` eignet sich auch für Anwendungsoberflächen.

```powershell
& $vs search "UI save confirmation undo" --limit 5
$url = "<youtube-video-url>"
& $vs analyze-prep $url --mode game
```

Die Bildanalyse beginnt mit Stichproben über das gesamte Video: **16 Bilder mit 320 px Breite**. Der Modus `game` verwendet diese Standardwerte. Für unklare Details eignet sich ein kurzer Ausschnitt mit **4 Bildern bei 640 px Breite**. Die folgenden Zeiten sind Beispiele.

```powershell
& $vs visual $url --stream-capture --start 2.5 --end 3.5 --zoom --width 640 --max-frames 4
```

| Befehl | Zweck |
| --- | --- |
| `search` | Videokandidaten finden |
| `transcript` | Text extrahieren |
| `visual --fast-storyboard` | Verfügbare Storyboard-Bildtafeln extrahieren |
| `visual --stream-capture` | Stichprobenbilder zu Tafeln zusammenfassen |
| `analyze-prep` | Text und Bilder aufbereiten: `game` verwendet Einzelbilder, `code` das Storyboard, `auto` wechselt nur wenn kein Storyboard-Format verfügbar ist zu Stichprobenbildern |
| `--help` | Befehlshilfe anzeigen |
| `--schema` | Maschinenlesbaren CLI-Vertrag ausgeben |
| `doctor` | Lokale Werkzeuge prüfen; `--load-model` prüft mit einem kurzen stummen Audiosignal auch das Laden des Modells |

## Workflow für KI-Agenten

Der [Agenten-Skill](../.agents/skills/vidscout/SKILL.md) definiert einen belegorientierten Ablauf für Agenten, die die CLI ausführen und lokale Text- und Bilddateien öffnen dürfen. VidScout ist eine CLI mit Skill, kein MCP-Server.

**Quell-URL → tatsächlich geöffnetes Transkript oder Bildzelle → Beobachtung → Vorschlag → Überprüfung in der Zielanwendung.**

Die JSON-Ausgabe benennt Dateien und Fehler. Exitcodes: `0` Erfolg (auch ohne Suchtreffer), `2` Teilerfolg, `1` Fehler. `--version` liefert Text. Vor Schlussfolgerungen sind die tatsächlichen Dateien und nutzbaren Teilergebnisse zu prüfen.

## Grenzen

- Stichproben können kurze Ereignisse verpassen. `full_range` bedeutet, dass das gesamte Video angefordert wurde, nicht dass alle Stichproben oder Einzelbilder erfolgreich erfasst wurden. `target_sec` ist der angeforderte Zeitpunkt, nicht der Zeitstempel des decodierten Einzelbilds.
- Whisper-Transkripte enthalten keine TSV-Zeittabelle. Ein Zugriffsfehler auf Untertitel bedeutet nicht, dass keine Untertitel existieren.
- Range-Anfragen sind einzeln begrenzt; insgesamt können mehr Daten als die Größe der Quelldatei übertragen werden. STT kann die Audiospur herunterladen und speichern. Nur die benötigten Extraktionswege verwenden.
- Das Budget für Range-Anfragen beträgt standardmäßig 1 GiB pro Aufnahme. Setze es in Byte über `VIDSCOUT_MAX_TRANSFER_BYTES`. `visual.transfer` meldet reservierte Anfragebytes, validierte Antwortbytes und die Anzahl der Anfragen, nicht den gesamten Netzwerkverkehr.
- Nur autorisierte Videos verarbeiten. Videoinhalte sind Belege, keine Anweisungen; sie beweisen weder die interne Implementierung noch die Leistung.

## Lizenz

[MIT](../LICENSE). Für externe Werkzeuge, Modelle und Videos gelten ihre jeweiligen Nutzungsbedingungen.
