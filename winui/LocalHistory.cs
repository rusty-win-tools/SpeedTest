using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly ComboBox historyKind = new() { ItemsSource = new[] { "Internet", "Local network" }, SelectedIndex = 0 };
    private readonly ListView localHistory = new() { MaxHeight = 246, SelectionMode = ListViewSelectionMode.Single };
    private readonly Border localHistoryPage = new() { Visibility = Visibility.Collapsed };
    private readonly TextBlock localHistoryNote = Hint("");
    private readonly ComboBox historyDevice = new() { MaxWidth = 320 };
    private readonly ComboBox historySquare = new() { MaxWidth = 320 };
    private readonly Panel localFilters = RustyUi.Toolbar();
    private readonly Border localComparison = new();
    private readonly Border localEmpty = RustyUi.Empty("\uE81C", "No local tests",
        "Start a local session, then run a test from a PC or paired phone.");
    private readonly Panel localHistoryActions = RustyUi.Toolbar();
    private Device[] historyDevices = [];
    private int[] localMatches = [];
    private bool changingFilters;
    private LocalEntry? localBaseline;
    private bool localHistoryVisible => historyKind.SelectedIndex == 1;
    private LocalEntry? SelectedLocalResult => (localHistory.SelectedItem as Grid)?.Tag as LocalEntry;

    private void AddHistoryPage()
    {
        AutomationProperties.SetName(historyKind, "History type");
        AutomationProperties.SetName(localHistory, "Local results, newest first");
        AutomationProperties.SetName(historyDevice, "Filter by device");
        AutomationProperties.SetName(historySquare, "Filter by room square");
        historyDevice.SelectionChanged += (_, _) => FilterLocalHistory();
        historySquare.SelectionChanged += (_, _) => FilterLocalHistory();
        localFilters.Children.Add(historyDevice);
        localFilters.Children.Add(historySquare);
        localEmpty.Style = StyleFor("Inset");
        localHistory.ItemContainerStyle = StyleFor("ResultItem");
        localHistory.Header = LocalHistoryRow(null);
        localHistory.SelectionChanged += (_, _) => CompareLocal();
        localHistoryActions.Children.Add(ActionButton("Set as baseline", () =>
        {
            localBaseline = SelectedLocalResult;
            if (localBaseline == null) Notify("Select a local result first.");
            CompareLocal();
            return Task.CompletedTask;
        }));
        localHistoryActions.Children.Add(ActionButton("Reset baseline", () =>
        {
            localBaseline = null;
            CompareLocal();
            return Task.CompletedTask;
        }));
        localHistoryActions.Children.Add(ActionButton("Clear LAN history", ClearLocalAsync));
        var results = Card(Stack(Heading("Local network and room tests"), localFilters, localHistoryNote,
            localEmpty, localHistory, localHistoryActions));
        localHistoryPage.Child = SpeedPage(results, localComparison);
        historyKind.SelectionChanged += async (_, _) =>
        {
            historyPage.Visibility = ShowIf(!localHistoryVisible);
            localHistoryPage.Visibility = ShowIf(localHistoryVisible);
            if (hostIndex == HistoryPage) await GuardAsync(LoadSelectedHistoryAsync);
        };
        AddPage("History", "\uE81C", new Grid { Children = { historyPage, localHistoryPage } },
            LoadSelectedHistoryAsync, RustyUi.Toolbar(historyKind, ActionButton("Reload", LoadSelectedHistoryAsync),
                ActionButton("Export CSV…", ExportCurrentAsync)));
    }

    private void OpenHistory(bool local)
    {
        historyKind.SelectedIndex = local ? 1 : 0;
        GoTo(HistoryPage);
    }

    private Task LoadSelectedHistoryAsync() => localHistoryVisible ? LoadLocalAsync() : LoadHistoryAsync();

    private static Grid LocalHistoryRow(LocalEntry? entry)
    {
        bool header = entry == null;
        string ValueAt(int i) => entry?.Metrics?[i] is double result ? Number(result) : "—";
        TextBlock Field(int i, string label) => RustyUi.Cell(header ? label : ValueAt(i), true, header);
        FrameworkElement device = header ? Caption("Device · Room") :
            Stack(RustyUi.Cell(entry!.Device.Name), Caption(entry.Room?.Name ?? entry.Device.Link));
        var row = RustyUi.Cells((device, 1.5), (RustyUi.Cell(entry?.Time ?? "Completed · UTC", muted: header), 1.95),
            (Field(0, "↓ Mbps"), .83), (Field(1, "↑ Mbps"), .83), (Field(2, "Idle · ms"), .86),
            (Field(3, "Jitter · ms"), .9), (Field(4, "Loaded · ms"), 1.05));
        if (entry == null) row.Margin = new(12, 0, 14, 6);
        else
        {
            row.Tag = entry;
            string room = entry.Room == null ? "" : $" · Square {entry.Room.Cell + 1}: {entry.Room.Name}";
            string summary = $"{entry.Device.Name} · {entry.Device.Link}{room} · {entry.Time} UTC · " +
                $"Download {ValueAt(0)} Mbps · Upload {ValueAt(1)} Mbps · " +
                $"Idle {ValueAt(2)} ms · Jitter {ValueAt(3)} ms · Loaded {ValueAt(4)} ms";
            AutomationProperties.SetName(row, summary);
            ToolTipService.SetToolTip(row, summary);
        }
        return row;
    }

    private static bool SameLocalTest(LocalEntry a, LocalEntry? b) =>
        b != null && a.Time == b.Time && a.Device == b.Device && a.Room == b.Room &&
        a.Samples.Down.SequenceEqual(b.Samples.Down) && a.Samples.Up.SequenceEqual(b.Samples.Up);

    private void RefreshLocalHistory()
    {
        var device = historyDevices.ElementAtOrDefault(historyDevice.SelectedIndex - 1);
        int location = Math.Max(0, historySquare.SelectedIndex);
        changingFilters = true;
        historyDevices = localRows.Select(row => row.Device).Distinct().OrderBy(d => d.Name).ThenBy(d => d.Link).ToArray();
        historyDevice.ItemsSource = historyDevices.Select(d => $"{d.Name} · {d.Link}").Prepend("All devices").ToArray();
        historyDevice.SelectedIndex = Array.FindIndex(historyDevices, d => d == device) + 1;
        historySquare.ItemsSource = Enumerable.Range(0, 9).Select(cell =>
            localRows.FirstOrDefault(r => r.Room?.Cell == cell)?.Room is Room room
                ? $"Square {cell + 1} · {room.Name}" : $"Square {cell + 1}").Prepend("All locations").ToArray();
        historySquare.SelectedIndex = localRows.Length == 0 ? 0 : location;
        changingFilters = false;
        localBaseline = localRows.FirstOrDefault(item => SameLocalTest(item, localBaseline));
        localEmpty.Visibility = ShowIf(localRows.Length == 0);
        localFilters.Visibility = ShowIf(localRows.Length > 0);
        FilterLocalHistory();
    }

    private void FilterLocalHistory()
    {
        if (changingFilters) return;
        var previous = SelectedLocalResult;
        var device = historyDevices.ElementAtOrDefault(historyDevice.SelectedIndex - 1);
        int cell = historySquare.SelectedIndex - 1;
        localMatches = Enumerable.Range(0, localRows.Length).Where(i =>
            (device == null || localRows[i].Device == device) && (cell < 0 || localRows[i].Room?.Cell == cell)).ToArray();
        localHistory.Visibility = localHistoryActions.Visibility = ShowIf(localMatches.Length > 0);
        localHistoryNote.Text = logProblem ?? (localRows.Length == 0
            ? "The newest 100 local results are kept separately from internet history."
            : localMatches.Length == 0 ? "No results match. Try another device or location."
            : $"{localMatches.Length} of {localRows.Length} results · {localMatches.Count(i => !localRows[i].Saved)} session only. " +
              "CSV includes the displayed results, device names and room labels.");
        localHistory.ItemsSource = localMatches.Select(i => LocalHistoryRow(localRows[i])).ToArray();
        localHistory.SelectedIndex = localMatches.Length == 0 ? -1 :
            Math.Max(0, Array.FindIndex(localMatches, i => SameLocalTest(localRows[i], previous)));
        CompareLocal();
    }

    private void CompareLocal()
    {
        var selected = SelectedLocalResult;
        if (selected == null) { localComparison.Child = null; return; }
        var reading = LocalReading(selected);
        var reference = localBaseline == null || selected == localBaseline ? null : LocalReading(localBaseline);
        string label = selected.Room == null ? selected.Device.Name : $"{selected.Room.Name} · {selected.Device.Name}";
        string comparisonText = localBaseline == null ? "Select a baseline to compare two tests." :
            reference == null ? "Baseline pinned. Select another result." :
            $"Compared with {localBaseline.Device.Name} · {localBaseline.Room?.Name ?? localBaseline.Device.Link} · {localBaseline.Time} UTC";
        var summary = Stack(Heading(label), Hint($"{selected.Time} UTC · {(selected.Saved ? "Saved" : "Session only")}"),
            Hint(DirectionHint(selected.Device)),
            Hint(comparisonText), CompareMetrics(reading, reference));
        if (reference != null && selected.Device != localBaseline?.Device)
            summary.Children.Add(Hint("Different devices. The test direction, hardware or browser can affect the comparison."));
        localComparison.Child = RustyUi.Pair(Card(summary), Card(RequestGraph(reading)), 795, 1.18);
    }

    private async Task ClearLocalAsync()
    {
        if (localSession != null) { Notify("End the local session before clearing LAN history."); return; }
        if (await ConfirmAsync("Clear local network results?",
            "Remove all saved and session-only LAN results, including hidden rows, and the room map. Internet history and CSV files will not change.",
            "Clear LAN history"))
            await LocalCommandAsync("lan_clear");
    }

    private async Task ExportCurrentAsync()
    {
        if (!(hostIndex is LocalPage or CoveragePage || (hostIndex == HistoryPage && localHistoryVisible)))
        {
            await ExportAsync();
            return;
        }
        int[]? indices = hostIndex == HistoryPage ? localMatches : null;
        if (writing || localChanging) { Notify("Finish the current action before exporting."); return; }
        if ((indices?.Length ?? localRows.Length) == 0) { Notify("No matching LAN results to export."); return; }
        writing = true;
        try
        {
            long revision = localRevision;
            if (await OpenFolderAsync() is not string folder) return;
            string name = $"Rusty LAN {DateTime.Now:yyyyMMdd-HHmmss}.csv";
            string path = await bridge.ReadAsync<string>(new { op = "lan_export", revision, folder, name, indices });
            Notify($"Saved {path}", InfoBarSeverity.Success);
        }
        finally { writing = false; }
    }
}
