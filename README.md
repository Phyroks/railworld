<img src="assets/railworld/banner.png" width="100%" alt="Railworld: Welten mit realistischem Bahnnetz, auf Knopfdruck geplant und gebaut">

# Railworld

[![App](https://github.com/Phyroks/railworld/actions/workflows/railworld-studio.yml/badge.svg)](https://github.com/Phyroks/railworld/actions/workflows/railworld-studio.yml)
[![Dienst](https://github.com/Phyroks/railworld/actions/workflows/railworld.yml/badge.svg)](https://github.com/Phyroks/railworld/actions/workflows/railworld.yml)
[![Download](https://img.shields.io/badge/Railworld_Studio-herunterladen-e0262b)](https://github.com/Phyroks/railworld/releases/tag/railworld-studio-latest)
![Minecraft](https://img.shields.io/badge/Minecraft-1.21.1_NeoForge-34b44c)

Minecraft-Welten mit einem realistischen deutschen Bahnnetz, auf Knopfdruck. Railworld legt eine Landschaft an,
vermisst sie, plant darauf Bahnhöfe, Hauptstrecken, Schnellfahrstrecken und Nebenbahnen und baut das Netz mit
[Create](https://modrinth.com/mod/create) für **Minecraft 1.21.1 mit NeoForge**: Erdbau, Brücken und Tunnel,
Gleise und Weichen, Signale und Oberleitung. Heraus kommt eine fertige Welt zum Spielen.

<img src="assets/railworld/app.png" width="100%" alt="Railworld Studio: ein Netzplan wartet auf Freigabe">

## 💜 Sponsors

These two projects support the development of Railworld:

<p align="center"><a href="https://hypeserv.com/?utm_source=modrinth&utm_medium=referral&utm_campaign=railworld"><img src="https://minecore.coreworks.digital/wiki/images/en/sponsors/sponsor-hypeserv.png" alt="HypeServ: game servers on their own hardware in Frankfurt" width="49%"></a> <a href="https://galaxybot.app/?utm_source=modrinth&utm_medium=referral&utm_campaign=railworld"><img src="https://minecore.coreworks.digital/wiki/images/en/sponsors/sponsor-galaxybot.png" alt="GalaxyBot: the Discord bot for tickets, voice support and team management" width="49%"></a></p>

## So sieht es aus

Aus der Welt „Ranzberg“ (32,8 × 32,8 km, 48 Bahnhöfe), so wie Railworld sie gebaut hat, mit dem Shader BSL.

<img src="assets/railworld/gallery/ranzberg-2.jpg" width="100%" alt="Schnellfahrstrecke auf einem Talviadukt mit Oberleitung, Ks-Signal und Kilometertafel">

<table>
  <tr>
    <td><img src="assets/railworld/gallery/ranzberg-1.jpg" alt="Brücke über eine Schlucht"></td>
    <td><img src="assets/railworld/gallery/ranzberg-3.jpg" alt="Viadukt über ein Tal mit Fluss"></td>
  </tr>
  <tr>
    <td><img src="assets/railworld/gallery/ranzberg-4.jpg" alt="Langes Viadukt am Hang"></td>
    <td><img src="assets/railworld/gallery/ranzberg-5.jpg" alt="Zweigleisige Strecke im Einschnitt zwischen Kirschbäumen"></td>
  </tr>
</table>

## Railworld Studio herunterladen

Unter [Releases](https://github.com/Phyroks/railworld/releases/tag/railworld-studio-latest): `.dmg` für macOS
(Apple Silicon), `.msi` oder `.exe` für Windows, `.deb` oder `.AppImage` für Linux. Die App ist nicht signiert:
macOS fragt beim ersten Start einmal nach (Rechtsklick → Öffnen), Windows SmartScreen ebenso (Weitere
Informationen → Trotzdem ausführen). In den Einstellungen gibt man den Ordner mit den Mods für Minecraft 1.21.1
NeoForge an und, falls nötig, Java 21.

## Teile

| Ordner | Was es ist |
|---|---|
| [`railworld-studio/`](railworld-studio) | Die App: Welten bestellen, den Netzplan auf der Karte ansehen und freigeben, die fertige Welt speichern. Rechnet auf diesem Rechner oder auf eigenen Servern. |
| [`railworld/`](railworld) | Der Dienst, der die Welten baut: ein NeoForge-Server je Auftrag, Gelände, Vermessung, Planung, Bau, Zip. Mit Install-Script und Docker-Image für Server. |
| [`railgen/`](railgen) | Der Planer: Bahnhöfe, Trassen, Brücken und Tunnel, Signale und Oberleitung auf dem vermessenen Gelände. |

Gebaut wird die Welt von den Mods Create Optimized Rails (Erdbau, Gleise, Oberleitung) und Create Managed Railways
(Signale), dazu Create: Pantographs & Wires. Die App schickt die Mods selbst an ihre Server.

## Ablauf

1. In der App eine Welt bestellen: Kartengröße, Bahnhöfe, Abstand, Nebenbahnen, Seed.
2. Der Dienst legt die Welt an, vermisst das Gelände und plant das Netz.
3. Die App zeigt den Netzplan auf der Karte: **So bauen** oder **Anderer Seed**. Wer das nicht braucht, lässt die
   Welt ohne Rückfrage durchbauen.
4. Der Dienst baut das Netz. Danach lässt sich die Welt samt Mods aus der App speichern.

## Einen Server einrichten

In der App unter **Einstellungen → Server hinzufügen** stehen beide Befehle mit Token zum Kopieren.

Mit systemd (Ubuntu, Debian, Fedora …):

```sh
curl -fsSL https://raw.githubusercontent.com/Phyroks/railworld/main/railworld/install.sh | sudo sh -s -- --token <token>
```

Mit Docker:

```sh
docker run -d --name railworld --restart unless-stopped -p 7878:7878 \
  -e RAILWORLD_TOKEN=<token> -v railworld:/data ghcr.io/phyroks/railworld:latest
```

Beide geben am Ende die Adresse aus, die in der App einzutragen ist. Die Programme baut der Workflow
[`railworld.yml`](.github/workflows/railworld.yml) bei jedem Push ins Release `railworld-latest` und nach ghcr.io.

## Herkunft

Railworld ist aus [Arnis](https://github.com/louis-e/arnis) hervorgegangen, das Minecraft-Welten aus OpenStreetMap
erzeugt. Dessen Code liegt weiter in diesem Repository (`src/`, die Arnis-App und ihr Import von Bahnstrecken aus
OpenStreetMap); seine Beschreibung steht in [README-arnis.md](README-arnis.md).
