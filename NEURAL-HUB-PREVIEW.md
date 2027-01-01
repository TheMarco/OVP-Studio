# OVP Studio 0.10.0 · Neural Creative Suite preview

The [preview source](https://github.com/TheMarco/OVP-Studio/tree/codex/neural-hub-preview) adds a shared Neural Hub menu and an offline guide. The [published 0.9.0 installers](https://github.com/TheMarco/OVP-Studio/releases/tag/v0.9.0) keep their independent setup. This preview has no public binary release.

## Try the Mac preview

1. Back up your project and close earlier pilot builds. Use an Apple silicon Mac with macOS 27 or later for this local package. It has a development signature. Keep your regular installation.
2. Open **Install OVP Studio**. Choose **Install Both** if Neural Hub is missing. Setup verifies and reuses a compatible Hub. Canceling the required step cancels the editor installation. The pilot apps go in **Home → Applications → Neural Hub Pilot**.
3. In the application menu next to the Apple logo, choose **Manage Hub Connections…**. Pick **Connect…** beside any listed provider or **Add MCP Server** for your own endpoint. Hub starts offline and asks before going online. **Help → Neural Hub Help** works offline.

Open a project and choose **File → Create in Neural Hub…**. To receive a color card or reference tone sent from another app, choose **File → Import from Neural Hub…** within ten minutes. Review the current project and cut. Import adds a file to the media library. You decide where to place it.

## Compatibility and rollback

The Hub keeps sign-ins for the current session. Connecting lets you inspect a provider’s tools. Only compatible actions appear in the editor. Existing accounts and paid actions remain in their original apps. To return to the published version, quit the pilot, open the regular editor and use your project backup. Leave Hub in place if another pilot editor uses it. Rerun setup to repair a missing Hub.

The desktop source adds Hub media intake. Existing project files, agent permissions and V5 commands keep their current behavior. Windows and Linux require separate native builds. This preview kit contains Mac installers only.

Build from the [Hub 0.2.0 instructions](https://github.com/TheMarco/Neural-Hub/blob/main/docs/HANDOFF.md) with the matching SDK and editor branches. See [Using Neural Hub](https://github.com/TheMarco/Neural-Hub/blob/main/docs/Using%20Neural%20Hub.md) for instructions on sharing results between apps.
