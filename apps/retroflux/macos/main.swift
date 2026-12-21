// Private playtest launcher. Only the bundled player runs code; a selected
// file always goes after -- and is never interpreted as a command or plugin.
import AppKit

@MainActor
final class Launcher: NSObject, NSApplicationDelegate, NSOpenSavePanelDelegate {
    private let files = FileManager.default
    private let saves = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("Retroflux/Playtest/Saves", isDirectory: true)
    private var formats: Set<String> = ["pulse", "zip", "gb", "gbc", "gba", "nes", "sfc", "smc", "swc", "fig", "bs", "st"]

    private var playing = false

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        // The player owns save locks. Let its window close and checkpoint
        // normally instead of killing it or abandoning its diagnostics pipe.
        playing ? .terminateCancel : .terminateNow
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        let menu = NSMenu()
        let item = menu.addItem(withTitle: "Retroflux", action: nil, keyEquivalent: "")
        let actions = NSMenu()
        actions.addItem(withTitle: "Show Saves", action: #selector(showSaves), keyEquivalent: "s").target = self
        actions.addItem(.separator())
        actions.addItem(withTitle: "Quit Retroflux", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        item.submenu = actions
        NSApp.mainMenu = menu
        let previews = Bundle.main.object(forInfoDictionaryKey: "RetrofluxPreviews") as? [String] ?? []
        if previews.contains("genesis") { formats.formUnion(["md", "gen", "sms", "gg"]) }
        if previews.contains("psx") { formats.formUnion(["cue", "chd"]) }
        if previews.count == 1 { formats.insert("bin") }
        do {
            try files.createDirectory(at: saves.appendingPathComponent("system"), withIntermediateDirectories: true)
        } catch {
            showError("Could not open the saves folder", error.localizedDescription)
            NSApp.terminate(nil)
            return
        }
        chooseGame()
    }

    func panel(_ sender: Any, shouldEnable url: URL) -> Bool {
        url.hasDirectoryPath || formats.contains(url.pathExtension.lowercased())
    }

    @objc private func showSaves() { NSWorkspace.shared.open(saves) }

    private func chooseGame() {
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        let panel = NSOpenPanel()
        panel.delegate = self
        panel.message = "Choose a game or a single-cartridge ZIP. Press P for the menu and Esc to return here."
        panel.prompt = "Play"
        let button = NSButton(title: "Show Saves", target: self, action: #selector(showSaves))
        let controls = NSTextField(labelWithString: "Move: arrows    Buttons: Z X A S    Shoulders: Q W\nStart: Return    Select: right Shift    Save: F2    Load: F4")
        let accessory = NSStackView(views: [controls, button])
        accessory.spacing = 20
        accessory.setFrameSize(accessory.fittingSize)
        panel.accessoryView = accessory
        panel.begin { [self] response in
            guard response == .OK, let url = panel.url else {
                NSApp.terminate(nil)
                return
            }
            do { try play(url) } catch {
                showError("Could not start Retroflux", error.localizedDescription)
                chooseGame()
            }
        }
    }

    private func play(_ game: URL) throws {
        let process = Process()
        process.executableURL = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/retroflux")
        process.arguments = ["run", "--native", "--save-dir", saves.path, "--", game.path]
        let errors = Pipe()
        process.standardError = errors
        try process.run()
        playing = true
        NSApp.setActivationPolicy(.accessory)
        // Drain while playing so a long session cannot fill the pipe or retain
        // unbounded logs. Keep only the tail for local error reporting.
        DispatchQueue.global().async {
            var tail = Data()
            while true {
                let chunk = errors.fileHandleForReading.availableData
                if chunk.isEmpty { break }
                tail = (tail + chunk).suffix(4096)
            }
            process.waitUntilExit()
            let detail = String(decoding: tail, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            DispatchQueue.main.async { [self] in
                playing = false
                NSApp.setActivationPolicy(.regular)
                if process.terminationStatus != 0 {
                    showError("Retroflux stopped", detail.isEmpty ? "The player exited unexpectedly." : detail)
                }
                chooseGame()
            }
        }
    }

    private func showError(_ title: String, _ detail: String) {
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = detail
        alert.runModal()
    }
}

let app = NSApplication.shared
let launcher = Launcher()
app.delegate = launcher
app.run()
