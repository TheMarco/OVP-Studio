# OVP Studio 0.10.0 · Neural Creative Suite

The [Hub integration](https://github.com/TheMarco/OVP-Studio/tree/codex/neural-hub) adds a shared Neural Hub menu and an offline guide. The [published 0.9.0 installers](https://github.com/TheMarco/OVP-Studio/releases/tag/v0.9.0) keep their independent setup. [Download the Mac installer](https://github.com/TheMarco/NeuralCreativeSuite/releases/download/v0.2.0/Install-OVP-Studio-0.10.0-macOS-arm64.zip) or open **Neural Hub → Apps** to install OVP Studio.

[Neural Creative Suite](https://themarco.github.io/NeuralCreativeSuite/) · [All five manuals](https://themarco.github.io/NeuralCreativeSuite/#guides)

## Windows and Linux test builds

Install the matching test kit, open **Neural Hub → Apps** and launch this editor. In **Neural Hub** in the editor toolbar, choose **Manage Hub Connections…** to review access. The test kit uses a separate Hub profile. Existing standalone downloads use their own setup.

Maintainers can run the installed executable with `--check-neural-hub` to check that Hub recognizes this copy and can report local help status. A successful check exits with code 0, even without the optional model. It leaves your projects and AI settings alone. The integration workflow checks both the enrolled copy and an identical copy outside the installation. It produces no public download.

## Set up on Mac

1. Back up your project and quit earlier versions. Use an Apple silicon Mac with macOS 27 or later. Apple has notarized the signed Mac installers.
2. Open **Install OVP Studio**. Choose **Install Both** if Neural Hub is missing. Setup verifies and reuses a compatible Hub. Canceling the required step cancels the editor installation. The apps go in **Home → Applications → Neural Creative Suite**.
3. In the application menu next to the Apple logo, choose **Manage Hub Connections…**. Pick **Connect…** beside any listed provider or **Add MCP Server** for your own endpoint. Hub starts offline and asks before going online. **Help → Neural Hub Help** opens the connection guide.
4. Choose **Help → OVP Studio Help** for the editor manual. In the complete Mac kit, **All guides** opens any of the five manuals offline.

Open a project and choose **File → Create in Neural Hub…**. To receive a color card or reference tone sent from another app, choose **File → Import from Neural Hub…** within ten minutes. Review the current project and cut. Import adds a file to the media library. You decide where to place it.

## Ask Studio

Choose **Help → Ask Studio…**, try “How do I do color grading?” and choose **Show me**. Search, the guide and the full manual work offline. Choose **Stuck?** beside the control for a way forward or ask “That didn’t work” about the current step. For an optional reading highlight, review the model terms in **Neural Hub → Local AI**, install once or copy the verified Studio model, then turn on **Use local AI** in Ask Studio. Only your question and relevant manual passages go to the shared local model. The original file stays in place.

## Compatibility and rollback

The Hub keeps sign-ins for the current session. Connecting lets you inspect a provider’s tools. Only compatible actions appear in the editor. Existing accounts and paid actions remain in their original apps. To return to the earlier version, quit this version, open the regular editor and use your project backup. Leave Hub in place if another editor uses it. Rerun setup to repair a missing Hub.

The desktop source adds Hub media intake. Existing project files, agent permissions and V5 commands keep their current behavior. Windows and Linux require separate native builds. This kit contains Mac installers only.

Build from the [Hub 0.2.0 instructions](https://github.com/TheMarco/NeuralCreativeSuite/blob/main/docs/HANDOFF.md) with the matching SDK and editor branches. See [Using Neural Hub](https://github.com/TheMarco/NeuralCreativeSuite/blob/main/docs/Using%20Neural%20Hub.md) for instructions on sharing results between apps.
