using System.Net.NetworkInformation;
using System.Runtime.InteropServices.WindowsRuntime;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.ApplicationModel.DataTransfer;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed record Adapter(string Name, string Ip);
    private sealed record LocalOptions(Adapter[] Adapters, string Name, int Rounds, int Block, int Probes);
    private sealed record Device(string Name, string Link);
    private sealed record Room(string Name, int Cell);
    private sealed record Samples(long[] Idle, long[] Down, long[] Up, long[] Loaded);
    private sealed record LocalEntry(Device Device, Room? Room, Samples Samples, string? Time = null,
        bool Saved = false, double?[]? Metrics = null);
    private sealed record Peer(string Id, Device Device, string Address, string Status, double?[]? Latest, string? Error);
    private sealed record LocalSession(Peer[] Peers, bool Busy, int Pending, string Message, string? Warning,
        LocalEntry? Live, bool Inviting, bool Closed);
    private sealed record Invitation(string Url, int Size, string Modules);
    private sealed record LocalReply(LocalSession? Session, double?[]? Metrics, Invitation? Invitation,
        LocalEntry[]? Entries, long Revision, string? Warning);

    private readonly DispatcherTimer localTimer = new() { Interval = TimeSpan.FromMilliseconds(450) };
    private readonly ComboBox adapter = new() { Header = "Private network", HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly TextBox deviceName = new() { Header = "Name shown to other devices", MaxLength = 32 };
    private readonly CheckBox keepLocal = new() { Content = "Save LAN history", IsChecked = true };
    private readonly TextBlock adapterHint = Hint("Checking available adapters...");
    private readonly TextBlock localAddress = Hint("");
    private readonly TextBlock localStatus = Text("");
    private readonly TextBlock localWarning = Hint("");
    private readonly Border localSetup = new(), localConnected = new(), localPairing = new();
    private readonly Border localChart = new(), localMetrics = new();
    private readonly ProgressBar localProgress = new() { Maximum = 1 };
    private readonly ListView devices = new() { SelectionMode = ListViewSelectionMode.Single, MaxHeight = 268 };
    private readonly Border noDevices = RustyUi.Empty("\uE839", "Waiting for a device",
        "Start a local session on a second PC, run the companion, or pair a phone. Devices must be on the same subnet.");
    private readonly Border deviceCard = new();
    private readonly TextBlock deviceDetail = Hint("");
    private readonly Panel localActions = RustyUi.Toolbar(), localTests = RustyUi.Toolbar();
    private readonly Panel localCancel = RustyUi.Toolbar(), localAll = RustyUi.Toolbar();
    private readonly Panel phoneActions = RustyUi.Toolbar();
    private readonly StackPanel prepareLocal = new() { Spacing = 12 };
    private Button localStart = null!;
    private LocalOptions? localOptions;
    private LocalSession? localSession;
    private LocalEntry[] localRows = [];
    private Peer[] peers = [];
    private Reading? localReading;
    private long localRevision;
    private bool localChanging, localPolling;
    private string? logProblem;
    private Peer? SelectedPeer => peers.ElementAtOrDefault(devices.SelectedIndex);

    private void AddLocalPages()
    {
        localTimer.Tick += async (_, _) => await GuardAsync(() => LocalCommandAsync("lan_state"));
        adapter.SelectionChanged += (_, _) => UpdateAdapter();
        localStart = ActionButton("Start session", StartLocalAsync, true);
        localSetup.Style = StyleFor("Card");
        localSetup.Child = Stack(Heading("Test between devices, not through the internet"),
            Hint("Choose a trusted network. You can run this PC as a test station for 30 minutes."),
            RustyUi.Pair(adapter, deviceName, 620), adapterHint,
            RustyUi.Toolbar(localStart, ActionButton("Refresh adapters", LoadAdaptersAsync), keepLocal));
        localConnected.Style = StyleFor("Card");
        localConnected.Child = Stack(RustyUi.Pair(Stack(Heading("Local session"), localAddress),
            RustyUi.Toolbar(ActionButton("Pair phone", () => LocalCommandAsync("lan_invite")),
                ActionButton("End session", StopLocalAsync)), 650, 1.3),
            localStatus, localProgress);
        localPairing.Style = deviceCard.Style = localChart.Style = StyleFor("Card");
        noDevices.Style = StyleFor("Inset");
        localWarning.Visibility = localConnected.Visibility = localPairing.Visibility = Visibility.Collapsed;
        localMetrics.Visibility = localChart.Visibility = deviceCard.Visibility = Visibility.Collapsed;
        AutomationProperties.SetName(localProgress, "Local measurement progress");
        AutomationProperties.SetName(devices, "Nearby test devices");
        devices.ItemContainerStyle = StyleFor("ResultItem");
        devices.Header = DeviceRow(null);
        devices.SelectionChanged += (_, _) => UpdateSelectedDevice();
        localTests.Children.Add(ActionButton("Test device", TestPeerAsync, true));
        localTests.Children.Add(ActionButton("Test a room", () =>
        {
            roomDevice.SelectedIndex = devices.SelectedIndex;
            GoTo(CoveragePage);
            return Task.CompletedTask;
        }));
        phoneActions.Children.Add(ActionButton("Disconnect", () => LocalCommandAsync("lan_disconnect", SelectedPeer?.Id)));
        localAll.Children.Add(ActionButton("Test all", () => LocalCommandAsync("lan_all")));
        localCancel.Children.Add(ActionButton("Cancel tests", () => LocalCommandAsync("lan_cancel")));
        localActions.Children.Add(localAll);
        localActions.Children.Add(localCancel);
        localActions.Children.Add(ActionButton("LAN history", () => { OpenHistory(true); return Task.CompletedTask; }));
        localAll.Visibility = localCancel.Visibility = Visibility.Collapsed;
        deviceCard.Child = Stack(Heading("Nearby devices"), noDevices, devices, deviceDetail,
            RustyUi.Toolbar(localTests, phoneActions),
            Hint("48 MiB each way per device. Test all runs ready devices in sequence. Rates are measured from this PC, or from the browser for paired phones."));
        var guide = RustyUi.Pair(
            RustyUi.Empty("\uE8CC", "Computer or NAS", "Start a session on both PCs or run the companion (see Worksets > Guide). Only participating devices appear."),
            RustyUi.Empty("\uE8EA", "Phone or tablet", "Start a session here, select Pair phone and scan the QR code. No app or account needed."), 690);
        prepareLocal.Children.Add(localSetup);
        prepareLocal.Children.Add(guide);
        AddPage("Local network", "\uE968",
            SpeedPage(prepareLocal, localConnected, localWarning, localPairing, deviceCard, localMetrics, localChart),
            LoadLocalAsync, localActions);
        AddCoveragePage();
    }

    private async Task LoadLocalAsync()
    {
        if (hostIndex is LocalPage or CoveragePage) historyKind.SelectedIndex = 1;
        if (localOptions == null) await LoadAdaptersAsync();
        await LocalCommandAsync("lan_state");
    }

    private async Task LoadAdaptersAsync()
    {
        if (localSession != null) return;
        string? previous = localOptions?.Adapters.ElementAtOrDefault(adapter.SelectedIndex)?.Ip;
        localOptions = await bridge.ReadAsync<LocalOptions>(new { op = "lan_options" });
        if (deviceName.Text.Length == 0) deviceName.Text = localOptions.Name;
        adapter.ItemsSource = localOptions.Adapters.Select(a => $"{a.Name} · {a.Ip}").ToArray();
        adapter.SelectedIndex = localOptions.Adapters.Length == 0 ? -1 :
            Math.Max(0, Array.FindIndex(localOptions.Adapters, a => a.Ip == previous));
        UpdateAdapter();
    }

    private void UpdateAdapter()
    {
        bool available = adapter.SelectedIndex >= 0;
        localStart.IsEnabled = available;
        adapterHint.Text = available
            ? "Nothing is shared until you start. Use Ethernet on this PC for more consistent Wi-Fi coverage readings."
            : "No private IPv4 address found. Connect to Wi-Fi or Ethernet, then refresh adapters.";
    }

    private static string LinkType(string address)
    {
        try
        {
            var nic = NetworkInterface.GetAllNetworkInterfaces().FirstOrDefault(item =>
                item.GetIPProperties().UnicastAddresses.Any(a => a.Address.ToString() == address));
            return nic?.NetworkInterfaceType switch
            {
                NetworkInterfaceType.Wireless80211 => "Wi-Fi",
                NetworkInterfaceType.Ethernet or NetworkInterfaceType.GigabitEthernet => "Ethernet",
                _ => "PC"
            };
        }
        catch (NetworkInformationException) { return "PC"; }
    }

    private async Task StartLocalAsync()
    {
        if (running || reviewing) { Notify("Finish the internet test first."); return; }
        if (localOptions?.Adapters.ElementAtOrDefault(adapter.SelectedIndex) is not Adapter nic) return;
        string name = deviceName.Text.Trim();
        if (name.Length == 0) { Notify("Enter a device name."); return; }
        bool save = keepLocal.IsChecked == true;
        if (!await ConfirmAsync("Start on this trusted network?",
            $"For 30 minutes, {name} ({nic.Ip}) will advertise its name and accept Rusty tests from this subnet. " +
            "Each test transfers up to 48 MiB each way. Only generated data is used. Local HTTP is not encrypted.\n\n" +
            (save ? "Save device names, room labels and measurements on this PC." :
                "Keep measurements only until the window closes."), "Start session")) return;
        string link = await Task.Run(() => LinkType(nic.Ip));
        if (hostClosing) return;
        localAddress.Text = $"{name} · {link} · {nic.Ip}";
        await LocalCommandAsync("lan_open", ip: nic.Ip, device: new Device(name, link), save: save);
    }

    private async Task StopLocalAsync()
    {
        if (localSession?.Busy == true && !await ConfirmAsync("Stop local tests?",
            "Incomplete tests will be discarded. All paired browsers will be disconnected.", "End session")) return;
        await LocalCommandAsync("lan_stop");
    }

    private Task TestPeerAsync()
    {
        if (SelectedPeer is { Status: "Ready" } peer) return LocalCommandAsync("lan_test", peer.Id);
        Notify("Select a ready device first.");
        return Task.CompletedTask;
    }

    private async Task LocalCommandAsync(string op, string? peer = null, Room? room = null,
        string? ip = null, Device? device = null, bool save = false)
    {
        bool poll = op == "lan_state";
        if (localChanging || (poll && localPolling)) return;
        if (poll) localPolling = true;
        else localChanging = true;
        try
        {
            var response = await bridge.ReadAsync<LocalReply>(new
            {
                op, peer, ip, revision = localRevision, save,
                confirmed = op is "lan_open" or "lan_clear",
                device = device == null ? null : new { name = device.Name, link = device.Link },
                room = room == null ? null : new { name = room.Name, cell = room.Cell }
            });
            if (!hostClosing) RenderLocal(response);
        }
        catch (PreviewException ex) when (ex.Disconnected)
        {
            localTimer.Stop();
            localRevision = 0;
            RenderLocal(new(null, null, null, null, 0, "Engine disconnected. Start a new session to reconnect."));
            throw;
        }
        finally
        {
            if (poll) localPolling = false;
            else localChanging = false;
        }
    }

    private static Grid DeviceRow(Peer? peer)
    {
        bool header = peer == null;
        TextBlock RateColumn(int index, string label) => RustyUi.Cell(header ? label :
            peer?.Latest?[index] is double value ? Number(value) : "—", true, header);
        FrameworkElement name = header ? Caption("Device") :
            Stack(RustyUi.Cell(peer!.Device.Name), Caption(peer.Address));
        var row = RustyUi.Cells((name, 1.7), (RustyUi.Cell(peer?.Device.Link ?? "Link", muted: header), 1.05),
            (RustyUi.Cell(peer?.Status ?? "Status", muted: header), .86),
            (RateColumn(0, "↓ Mbps"), .92), (RateColumn(1, "↑ Mbps"), .92),
            (RateColumn(2, "Idle · ms"), .85), (RateColumn(4, "Loaded · ms"), 1.08));
        if (peer == null) row.Margin = new(12, 0, 14, 6);
        else
        {
            string summary = $"{peer.Device.Name} · {peer.Address} · {peer.Device.Link} · {peer.Status}";
            if (peer.Error != null) summary += " · " + peer.Error;
            AutomationProperties.SetName(row, summary);
            ToolTipService.SetToolTip(row, summary);
        }
        return row;
    }

    private void UpdateSelectedDevice()
    {
        var peer = SelectedPeer;
        localTests.Visibility = ShowIf(peer?.Status == "Ready" && localSession?.Busy == false);
        phoneActions.Visibility = ShowIf(peer?.Device.Link == "Browser" && localSession?.Busy == false);
        deviceDetail.Visibility = ShowIf(peer != null);
        deviceDetail.Text = peer?.Error ?? (peer?.Latest?[3] is double jitter
            ? $"Last successful test · {peer.Device.Name} · Jitter {Number(jitter)} ms"
            : peer?.Device.Link == "Browser" ? "Keep the browser page open. You can start from either screen."
            : "Choose a device to test or use Test all.");
    }

    private void UpdateDevices(Peer[] next)
    {
        if (next.Length != peers.Length || next.Where((p, i) =>
            p.Id != peers[i].Id || p.Status != peers[i].Status || p.Error != peers[i].Error ||
            !(p.Latest ?? []).SequenceEqual(peers[i].Latest ?? [])).Any())
        {
            string? chosen = SelectedPeer?.Id;
            string? mapping = peers.ElementAtOrDefault(roomDevice.SelectedIndex)?.Id;
            peers = next;
            int Find(string? id) => peers.Length == 0 ? -1 : Math.Max(0, Array.FindIndex(peers, p => p.Id == id));
            devices.ItemsSource = peers.Select(DeviceRow).ToArray();
            devices.SelectedIndex = Find(chosen);
            roomDevice.ItemsSource = peers.Select(p => $"{p.Device.Name} · {p.Address}").ToArray();
            roomDevice.SelectedIndex = Find(mapping);
        }
        devices.Visibility = ShowIf(peers.Length != 0);
        noDevices.Visibility = ShowIf(peers.Length == 0);
        localAll.Visibility = ShowIf(localSession?.Busy == false && peers.Any(p => p.Status == "Ready"));
        UpdateSelectedDevice();
    }

    private void RenderLocal(LocalReply reply)
    {
        localRevision = reply.Revision;
        if (reply.Session is { Closed: true } ended) Notify(ended.Message);
        localSession = reply.Session is { Closed: false } active ? active : null;
        bool connected = localSession != null;
        bool busy = localSession?.Busy == true;
        if (connected && !localTimer.IsEnabled) localTimer.Start();
        if (!connected) localTimer.Stop();
        prepareLocal.Visibility = ShowIf(!connected);
        localConnected.Visibility = deviceCard.Visibility = ShowIf(connected);
        localProgress.Visibility = localCancel.Visibility = ShowIf(busy);
        logProblem = reply.Warning;
        if (logProblem != null) keepLocal.IsChecked = false;
        keepLocal.IsEnabled = logProblem == null;
        localWarning.Text = logProblem ?? localSession?.Warning ?? "";
        localWarning.Visibility = ShowIf(localWarning.Text.Length > 0);
        localStatus.Text = localSession?.Message ?? "";
        if (localSession is { Pending: > 0 }) localStatus.Text += $" · {localSession.Pending} waiting";
        if (localSession?.Inviting != true) localPairing.Child = null;
        else if (reply.Invitation is { } invitation) ShowInvitation(invitation);
        localPairing.Visibility = ShowIf(localPairing.Child != null);
        UpdateDevices(localSession?.Peers ?? []);
        if (reply.Entries != null)
        {
            string? previousName = localRows.FirstOrDefault(row => row.Room?.Cell == roomCell)?.Room?.Name;
            localRows = reply.Entries;
            if (roomName.Text == previousName && roomName.FocusState == FocusState.Unfocused) roomName.Text = "";
            RefreshLocalHistory();
            DrawCoverage();
        }
        UpdateRoomActions();
        ShowMeasurement(localSession?.Live, reply.Metrics, busy);
    }

    private void ShowInvitation(Invitation invite)
    {
        // Integer modules and a four-module quiet zone keep the QR legible at high DPI.
        int side = (invite.Size + 8) * 6;
        var bitmap = new WriteableBitmap(side, side);
        var pixels = new byte[side * side * 4];
        Array.Fill(pixels, (byte)255);
        for (int i = 0; i < invite.Modules.Length; i++)
        {
            if (invite.Modules[i] != '1') continue;
            int x = (4 + i % invite.Size) * 6, y = (4 + i / invite.Size) * 6;
            for (int dy = 0; dy < 6; dy++)
            for (int dx = 0; dx < 6; dx++)
                Array.Clear(pixels, ((y + dy) * side + x + dx) * 4, 3);
        }
        using (var stream = bitmap.PixelBuffer.AsStream()) stream.Write(pixels);
        bitmap.Invalidate();
        var image = new Image { Source = bitmap, Width = side / 1.5, Height = side / 1.5 };
        AutomationProperties.SetName(image, "One-use pairing QR code");
        var copy = ActionButton("Copy private link", () =>
        {
            var data = new DataPackage();
            data.SetText(invite.Url);
            if (!Clipboard.SetContentWithOptions(data, new ClipboardContentOptions
                { IsAllowedInHistory = false, IsRoamable = false }))
                throw new InvalidOperationException("Clipboard busy. Try again.");
            Notify("Link copied locally. Open it on the other device before it expires.");
            return Task.CompletedTask;
        });
        var note = Stack(Heading("Scan to join"),
            Text("Open the code with your phone camera, then tap Join local session. Keep that page open."),
            Hint("One use · Expires in two minutes. Anyone with the link on this subnet can join."),
            RustyUi.Toolbar(copy, ActionButton("Revoke", () => LocalCommandAsync("lan_revoke"))));
        note.VerticalAlignment = VerticalAlignment.Center;
        localPairing.Child = Row(image, note, new Border());
    }

    private Reading LocalReading(LocalEntry entry)
    {
        var options = localOptions ?? throw new InvalidOperationException("Missing the LAN test profile.");
        int total = options.Block * options.Rounds;
        string size = $"{total / (1024 * 1024)} MiB";
        var plan = new Plan("Local", true, 2 + options.Probes + options.Rounds * 4, options.Rounds,
            size, size, total, total);
        Rate[] Rates(long[] timings) => timings.Select(us =>
            new Rate(8.0 * options.Block / us, options.Block, us / 1000.0)).ToArray();
        string[] names = ["Download", "Upload", "Idle", "Jitter", "Loaded"];
        var metrics = names.Select((name, i) => new Metric(name, i < 2 ? "Mbps" : "ms", entry.Metrics?[i])).ToArray();
        return new Reading(entry.Time, plan, metrics, Rates(entry.Samples.Down), Rates(entry.Samples.Up),
            entry.Samples.Idle.Select(us => us / 1000.0).ToArray());
    }

    private static string DirectionHint(Device device) => device.Link == "Browser"
        ? "Download to the browser · Upload to this PC" : "Download to this PC · Upload to the peer";

    private void ShowMeasurement(LocalEntry? entry, double?[]? metrics, bool busy)
    {
        localMetrics.Visibility = localChart.Visibility = ShowIf(entry != null);
        localProgress.IsIndeterminate = busy && entry == null;
        if (entry == null)
        {
            localReading = null;
            return;
        }
        var reading = LocalReading(entry with { Metrics = metrics });
        if (SameReading(localReading, reading)) return;
        localReading = reading;
        localProgress.Value = (reading.Latencies.Length + reading.Down.Length + reading.Up.Length) /
            (double)(localOptions!.Probes + 2 * reading.Plan.Rounds);
        localMetrics.Child = RustyUi.Tiles(reading.Metrics.Select(m =>
            RustyUi.Metric($"{m.Name} · {m.Unit}", Value(m, reading.Plan))), 126, 5);
        localChart.Child = Stack(Heading(entry.Room?.Name ?? entry.Device.Name),
            Hint(DirectionHint(entry.Device)), RequestGraph(reading, busy));
    }
}
