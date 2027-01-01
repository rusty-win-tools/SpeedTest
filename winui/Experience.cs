using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.Storage;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private const int LocalPage = 1, CoveragePage = 2, HistoryPage = 3;
    private sealed record Plan(string Profile, bool Upload, int Requests, int Rounds, string Down, string Up, int DownBytes, int UpBytes);
    private sealed record ReviewResponse(long Review, Plan Plan, string Origin, bool Save);
    private sealed record Metric(string Name, string Unit, double? Value);
    private sealed record Rate(double Mbps, int Bytes, double Milliseconds);
    private sealed record Reading(string? Time, Plan Plan, Metric[] Metrics, Rate[] Down, Rate[] Up, double[] Latencies);
    private sealed record TestState(bool Running, string Stage, string Detail, double Progress, Reading? Reading, bool CanSave, string? Warning, bool FocusUpload);
    private sealed record History(string? Problem, Reading[] Entries);

    private readonly DispatcherTimer testTimer = new() { Interval = TimeSpan.FromMilliseconds(250) };
    private readonly ComboBox profile = new() { MinWidth = 130, IsEnabled = false };
    private readonly CheckBox upload = new() { Content = "Synthetic upload", IsChecked = true };
    private readonly CheckBox remember = new() { Content = "Save locally", IsChecked = true };
    private readonly InfoBar storageWarning = new()
    {
        Severity = InfoBarSeverity.Warning, IsClosable = false, Title = "Local history unavailable",
        Message = "Tests can still run in this window. Repair the history file before saving results."
    };
    private readonly Border budget = new() { Child = Hint("Loading profiles…") };
    private readonly TextBlock stage = Heading("Ready");
    private readonly TextBlock detail = Text("No traffic until you confirm a test. Pause other transfers for a cleaner measurement.");
    private readonly ProgressBar progress = new() { Maximum = 1, Visibility = Visibility.Collapsed };
    private readonly StackPanel live = new() { Spacing = 10, Visibility = Visibility.Collapsed };
    private readonly Panel reviewAction = RustyUi.Toolbar();
    private readonly Panel cancelAction = RustyUi.Toolbar();
    private readonly Panel saveAction = RustyUi.Toolbar();
    private readonly ProgressRing dial = new() { Height = 164, Width = 164, IsIndeterminate = false, IsActive = true };
    private readonly TextBlock dialValue = Heading("—");
    private readonly ComboBox direction = new()
    {
        ItemsSource = new[] { "Download", "Upload" }, SelectedIndex = 0, IsEnabled = false,
        HorizontalAlignment = HorizontalAlignment.Center
    };
    private readonly Border requests = new() { VerticalAlignment = VerticalAlignment.Center };
    private readonly Border requestHint = RustyUi.Empty("\uE9D9", "Request rates",
        "Choose Review test (Ctrl+Enter) to check the data budget. Each completed payload will add a point to the graph.");
    private readonly ListView history = new() { MaxHeight = 232, SelectionMode = ListViewSelectionMode.Single };
    private readonly Border historyEmpty = RustyUi.Empty("\uE81C", "No saved tests",
        "Enable Save locally before testing or save a completed result from Internet.");
    private readonly StackPanel comparison = new() { Spacing = 10 };
    private readonly TextBlock historyNote = Hint("Reading local history…");
    private readonly Grid historyPage = new();
    private readonly Panel repair = RustyUi.Toolbar();
    private readonly Panel historyActions = RustyUi.Toolbar();
    private readonly TextBox csvName = new()
    {
        Header = "New CSV name (optional)", PlaceholderText = "Rusty Speed Test with the current date and time", MaxLength = 160
    };
    private readonly StackPanel planTable = new() { Spacing = 6 };
    private Plan[] plans = [];
    private Reading[] saved = [];
    private Reading? baseline, shown;
    private int? inspectedRequest;
    private bool running, reviewing, polling, writing, unsaved;

    private static TextBlock Text(string value) => new() { Text = value, TextWrapping = TextWrapping.Wrap };

    private static TextBlock Hint(string value)
    {
        var note = Caption(value);
        note.TextWrapping = TextWrapping.Wrap;
        note.TextTrimming = TextTrimming.None;
        return note;
    }

    private static StackPanel Stack(params UIElement[] items)
    {
        var panel = new StackPanel { Spacing = 8 };
        foreach (var item in items) panel.Children.Add(item);
        return panel;
    }

    private static ScrollViewer SpeedPage(params UIElement[] items)
    {
        var panel = Stack(items);
        panel.Spacing = 12;
        panel.Padding = new(0, 0, 8, 12);
        return new ScrollViewer { Content = panel };
    }

    private void BuildPages()
    {
        CanClosePreviewAsync = async () =>
        {
            if (reviewing || writing || localChanging) return false;
            if (running) return await ConfirmAsync("Stop this test and close?",
                "An incomplete test won’t be saved. Data already transferred may still count toward your plan." +
                (localRows.Any(row => !row.Saved) ? " Session-only LAN results will be discarded." : ""), "Stop and close");
            if (localSession != null || localRows.Any(row => !row.Saved))
                return await ConfirmAsync("Close Speed Test?",
                    "Local sharing will stop. Connected devices will disconnect and session-only results will be discarded." +
                    (unsaved ? " This also discards the unsaved internet result." : ""), "Close");
            return !unsaved || await ConfirmAsync("Discard this session-only result?",
                "Choose Cancel and then Save locally on Internet to keep it. Repair History first if unavailable.", "Discard and close");
        };
        AutomationProperties.SetName(profile, "Test profile");
        AutomationProperties.SetName(direction, "Gauge direction");
        AutomationProperties.SetName(dial, "No throughput measurement yet");
        AutomationProperties.SetName(progress, "Test progress");
        AutomationProperties.SetName(history, "Saved tests, newest first");
        history.ItemContainerStyle = StyleFor("ResultItem");
        history.Header = HistoryRow(null);
        storageWarning.ActionButton = ActionButton("Open history", () => { OpenHistory(false); return Task.CompletedTask; });
        profile.SelectionChanged += (_, _) => UpdateBudget();
        upload.Checked += (_, _) => UpdateBudget();
        upload.Unchecked += (_, _) => UpdateBudget();
        direction.SelectionChanged += (_, _) => UpdateDial();
        history.SelectionChanged += (_, _) => Compare();
        testTimer.Tick += async (_, _) =>
        {
            if (polling) return;
            polling = true;
            try { await GuardAsync(() => RequestStateAsync("state")); }
            finally { polling = false; }
        };
        AddAccelerator(VirtualKey.Enter, VirtualKeyModifiers.Control, async () =>
        {
            if (hostIndex == LocalPage) await GuardAsync(TestPeerAsync);
            else if (hostIndex == CoveragePage) await GuardAsync(TestRoomAsync);
            else if (hostIndex != HistoryPage || !localHistoryVisible) await GuardAsync(ReviewAsync);
        });
        AddAccelerator(VirtualKey.Escape, VirtualKeyModifiers.None, async () =>
        {
            if (running) await GuardAsync(() => RequestStateAsync("cancel"));
            else if (localSession?.Busy == true) await GuardAsync(() => LocalCommandAsync("lan_cancel"));
        });
        AddAccelerator(VirtualKey.H, VirtualKeyModifiers.Control, () =>
            OpenHistory(hostIndex is LocalPage or CoveragePage || (hostIndex == HistoryPage && localHistoryVisible)));
        AddAccelerator(VirtualKey.E, VirtualKeyModifiers.Control, async () => await GuardAsync(ExportCurrentAsync));
        var reviewButton = ActionButton("Review test", ReviewAsync, true);
        var cancelButton = ActionButton("Cancel test", () => RequestStateAsync("cancel"));
        ToolTipService.SetToolTip(reviewButton, "Review test (Ctrl+Enter)");
        ToolTipService.SetToolTip(cancelButton, "Cancel test (Esc)");
        reviewAction.Children.Add(reviewButton);
        cancelAction.Children.Add(cancelButton);
        saveAction.Children.Add(ActionButton("Save locally", async () =>
        {
            if (writing || reviewing || running) return;
            writing = true;
            try { await RequestStateAsync("save"); }
            finally { writing = false; }
        }));
        saveAction.Visibility = cancelAction.Visibility = Visibility.Collapsed;
        dialValue.FontSize = 21;
        dialValue.HorizontalAlignment = HorizontalAlignment.Center;
        var gaugeValue = Stack(new Viewbox { Child = dialValue, MaxWidth = 108, StretchDirection = StretchDirection.DownOnly },
            new TextBlock { Text = "Mbps", HorizontalAlignment = HorizontalAlignment.Center });
        gaugeValue.Spacing = 1;
        gaugeValue.VerticalAlignment = VerticalAlignment.Center;
        var gauge = Stack(new Grid { Children = { dial, gaugeValue } }, direction);
        gauge.VerticalAlignment = VerticalAlignment.Center;
        requestHint.Style = historyEmpty.Style = StyleFor("Inset");
        requests.Child = requestHint;
        var setup = Card(Stack(RustyUi.Pair(
            Stack(Heading("Cloudflare · speed.cloudflare.com"), RustyUi.Toolbar(profile, upload, remember)),
            RustyUi.Inset(budget), 780, 1.18), storageWarning,
            Hint("One direct HTTPS stream · Six timed latency samples after warm-up. Overhead and retransmissions add traffic. Data charges may apply.")));
        var status = Stack(Row(stage, detail, saveAction), progress);
        var graph = Card(RustyUi.Pair(gauge, requests, 620, .42));
        AddPage("Internet", "\uEC4A", SpeedPage(setup, status, live, graph), LoadPlansAsync,
            RustyUi.Toolbar(reviewAction, cancelAction));
        AddLocalPages();
        repair.Children.Add(ActionButton("Show folder", async () =>
        {
            string path = (await CallAsync(new { op = "history_folder" })).GetString()
                ?? throw new IOException("No history folder.");
            if (!await Launcher.LaunchFolderAsync(await StorageFolder.GetFolderFromPathAsync(path)))
                throw new IOException("Couldn’t open the history folder.");
        }));
        repair.Children.Add(ActionButton("Retry", LoadHistoryAsync));
        repair.Visibility = Visibility.Collapsed;
        historyActions.Children.Add(ActionButton("Set as baseline", () =>
        {
            baseline = saved.ElementAtOrDefault(history.SelectedIndex);
            if (baseline == null) Notify("Select a saved test first.");
            Compare();
            return Task.CompletedTask;
        }));
        historyActions.Children.Add(ActionButton("Reset baseline", () => { baseline = null; Compare(); return Task.CompletedTask; }));
        historyActions.Children.Add(ActionButton("Clear all", ClearAsync));
        historyEmpty.Visibility = history.Visibility = historyActions.Visibility = Visibility.Collapsed;
        var list = Card(Stack(RustyUi.Pair(Stack(Heading("Completed tests on this PC"), historyNote), historyActions, 795),
            repair, historyEmpty, history));
        var export = Card(RustyUi.Pair(Stack(Heading("Export all saved tests"),
            Hint("Choose a local folder for a new unencrypted CSV. Clearing history won’t remove exports.")),
            Stack(csvName, ActionButton("Choose export folder…", ExportAsync)), 710, .85));
        historyPage.Children.Add(SpeedPage(list, comparison, export));
        AddHistoryPage();
        AddPage("Method & privacy", "\uE946", BuildMethod(), LoadPlansAsync);
    }

    private async Task LoadPlansAsync()
    {
        if (hostIndex == 0) historyKind.SelectedIndex = 0;
        if (plans.Length != 0) return;
        plans = (await CallAsync(new { op = "plans" })).Deserialize<Plan[]>(JsonSerializerOptions.Web) ?? [];
        profile.ItemsSource = plans.Select(p => p.Profile).Distinct().ToArray();
        profile.SelectedItem = "Standard";
        profile.IsEnabled = true;
        planTable.Children.Add(PlanRow(null));
        foreach (var item in plans.Where(item => item.Upload)) planTable.Children.Add(PlanRow(item));
        UpdateBudget();
        var storage = await CallAsync(new { op = "history_status" });
        ShowHistoryHealth(storage.GetProperty("problem").GetString());
    }

    private void ShowHistoryHealth(string? problem)
    {
        storageWarning.IsOpen = problem != null;
        if (problem != null) remember.IsChecked = false;
        remember.IsEnabled = problem == null && !running && !reviewing;
        saveAction.Visibility = ShowIf(unsaved && problem == null);
    }

    private Plan? SelectedPlan() => plans.FirstOrDefault(p => p.Profile == profile.SelectedItem as string && p.Upload == (upload.IsChecked == true));
    private void UpdateBudget()
    {
        if (SelectedPlan() is not Plan plan) return;
        static StackPanel Amount(string name, string value)
        {
            var panel = Stack(RustyUi.Cell(name, true, true), RustyUi.Cell(value, true));
            panel.Spacing = 4;
            return panel;
        }
        budget.Child = RustyUi.Cells((Amount("Requests", $"{plan.Requests}"), .8),
            (Amount("Max download", plan.Down), 1.15),
            (Amount("Max upload", plan.Upload ? plan.Up : "Off"), 1));
        AutomationProperties.SetName(budget, $"{plan.Requests} requests · up to {plan.Down} download · " +
            (plan.Upload ? $"{plan.Up} synthetic upload" : "upload off"));
    }

    private async Task ReviewAsync()
    {
        if (running || reviewing || writing || localChanging) return;
        if (localSession != null)
        {
            if (!await ConfirmAsync("End local session first?",
                "Disconnect local devices before reviewing the internet test. This keeps the tests from sharing bandwidth.",
                "End session")) return;
            await LocalCommandAsync("lan_stop");
        }
        if (SelectedPlan() is not Plan choice) { Notify("Choose a test profile first."); return; }
        reviewing = true;
        profile.IsEnabled = upload.IsEnabled = remember.IsEnabled = false;
        try
        {
            var reply = await CallAsync(new
            {
                op = "review", plan = new { profile = choice.Profile, upload = choice.Upload }, save = remember.IsChecked == true
            });
            var review = reply.Deserialize<ReviewResponse>(JsonSerializerOptions.Web)
                ?? throw new InvalidDataException("Could not review this test.");
            string text = $"{review.Origin}\nMaximum payloads this run:\n" +
                $"Download: {review.Plan.Down} ({review.Plan.DownBytes:N0} bytes)\nSynthetic upload: {review.Plan.Up} ({review.Plan.UpBytes:N0} bytes)\n\n" +
                "Headers, replies, retransmissions and other overhead add traffic. Data charges may apply. Cloudflare sees your public IP and timing and may log requests. No files, identifiers or history are sent.\n\n" +
                (review.Save ? "Keep this result locally with the newest 100 tests." : "Session only. No automatic save.") +
                (unsaved ? "\nStarting replaces the unsaved result on Internet." : "");
            if (!await ConfirmAsync($"Run a {review.Plan.Profile} test?", text, "Connect and test"))
            {
                await CallAsync(new { op = "cancel" });
                return;
            }
            GoTo(0);
            direction.SelectedIndex = 0;
            inspectedRequest = null;
            Render(await CallAsync(new { op = "start", review = review.Review, confirmed = true }));
        }
        finally
        {
            reviewing = false;
            profile.IsEnabled = upload.IsEnabled = !running;
            remember.IsEnabled = !running && !storageWarning.IsOpen;
        }
    }

    private async Task RequestStateAsync(string op)
    {
        bool wasRunning = running;
        try { Render(await CallAsync(new { op })); }
        catch
        {
            if (op == "state") { testTimer.Stop(); SetRunning(false); stage.Text = "Status unavailable"; }
            throw;
        }
        if (wasRunning && !running && hostIndex == HistoryPage && !localHistoryVisible)
            await LoadHistoryAsync();
    }

    private void SetRunning(bool active)
    {
        running = active;
        progress.Visibility = ShowIf(active);
        reviewAction.Visibility = ShowIf(!active);
        cancelAction.Visibility = ShowIf(active);
        profile.IsEnabled = upload.IsEnabled = !active;
        remember.IsEnabled = !active && !storageWarning.IsOpen;
        if (active) testTimer.Start();
        else testTimer.Stop();
    }

    private void Render(JsonElement reply)
    {
        var test = reply.Deserialize<TestState>(JsonSerializerOptions.Web) ?? throw new InvalidDataException("Test state unavailable.");
        bool stageChanged = running != test.Running;
        SetRunning(test.Running);
        stage.Text = test.Stage;
        detail.Text = test.Detail;
        progress.Value = test.Progress;
        saveAction.Visibility = ShowIf(test.CanSave && !storageWarning.IsOpen);
        if (test.Warning != null) Notify(test.Warning, InfoBarSeverity.Warning);
        unsaved = test.CanSave;
        if (test.Reading == null)
        {
            shown = null;
            live.Children.Clear();
            live.Visibility = Visibility.Collapsed;
            requests.Child = requestHint;
            inspectedRequest = null;
            dial.Value = 0;
            dialValue.Text = "—";
            AutomationProperties.SetName(dial, "No throughput measurement yet");
            direction.SelectedIndex = 0;
            direction.IsEnabled = false;
            return;
        }
        bool changed = stageChanged || !SameReading(shown, test.Reading);
        shown = test.Reading;
        if (changed)
        {
            live.Children.Clear();
            live.Visibility = Visibility.Visible;
            live.Children.Add(RustyUi.Tiles(shown.Metrics.Select(metric =>
                RustyUi.Metric($"{metric.Name} · {metric.Unit}", Value(metric, shown.Plan))), 145, 4));
            live.Children.Add(Latencies(shown, running));
            requests.Child = RequestGraph(shown, running, inspectedRequest, index => inspectedRequest = index);
        }
        if (running) direction.SelectedIndex = test.FocusUpload ? 1 : 0;
        direction.IsEnabled = !running && shown.Plan.Upload;
        UpdateDial();
    }

    private static bool SameReading(Reading? first, Reading? second) =>
        first != null && second != null && first.Time == second.Time && first.Plan == second.Plan &&
        first.Down.SequenceEqual(second.Down) && first.Up.SequenceEqual(second.Up) &&
        first.Latencies.SequenceEqual(second.Latencies);

    private static string Number(double value) => value is > 0 and < 0.01 ? "<0.01" : value.ToString("0.##");
    private static string Value(Metric metric, Plan plan) => metric.Name == "Upload" && !plan.Upload ? "Off" :
        metric.Value.HasValue ? Number(metric.Value.Value) : "—";

    private static FrameworkElement Latencies(Reading reading, bool active = false)
    {
        if (reading.Latencies.Length == 0)
            return Hint(active ? "Waiting for HTTPS latency samples…" : "No HTTPS latency samples completed.");
        var samples = reading.Latencies.Select((ms, i) =>
        {
            var cell = RustyUi.Cell(Number(ms), true);
            AutomationProperties.SetName(cell, $"Latency sample {i + 1}: {Number(ms)} ms");
            return cell;
        });
        return RustyUi.Pair(Hint("HTTPS samples · ms"), RustyUi.Tiles(samples, 54, 6), 592, .31);
    }

    private static Grid HistoryRow(Reading? reading)
    {
        bool heading = reading == null;
        TextBlock Field(int index, string header) => RustyUi.Cell(reading == null ? header :
            Value(reading.Metrics[index], reading.Plan), true, heading);
        var when = heading ? Caption("Completed · UTC") : RustyUi.Cell(reading?.Time ?? "");
        var profile = heading ? Caption("Profile") : RustyUi.Cell(reading?.Plan.Profile ?? "");
        var row = RustyUi.Cells((when, 1.92), (profile, .95), (Field(0, "↓ Mbps"), .85), (Field(1, "↑ Mbps"), .85),
            (Field(2, "Latency · ms"), 1), (Field(3, "Jitter · ms"), .9));
        if (reading == null) row.Margin = new(12, 0, 14, 6);
        else
        {
            string summary = $"{reading.Time} UTC · {reading.Plan.Profile} · " +
                string.Join(" · ", reading.Metrics.Select(m => $"{m.Name}: {Value(m, reading.Plan)}" +
                    (m.Value.HasValue ? $" {m.Unit}" : "")));
            AutomationProperties.SetName(row, summary);
            ToolTipService.SetToolTip(row, summary);
        }
        return row;
    }

    private static StackPanel CompareMetrics(Reading reading, Reading? reference)
    {
        Grid Line(string name, string current, string? previous = null, string? difference = null, bool header = false)
        {
            var label = RustyUi.Cell(name, muted: header);
            var number = RustyUi.Cell(current, true, header);
            if (reference == null) return RustyUi.Cells((label, 1.45), (number, 1));
            label.TextWrapping = TextWrapping.Wrap;
            var change = RustyUi.Cell(difference ?? "", true, header);
            change.TextWrapping = TextWrapping.Wrap;
            change.TextTrimming = TextTrimming.None;
            return RustyUi.Cells((label, 1.55), (number, .95), (RustyUi.Cell(previous ?? "", true, header), .95), (change, 1.2));
        }
        var table = Stack(Line("Measurement", "Selected", "Baseline", "Change", true));
        for (int i = 0; i < reading.Metrics.Length; ++i)
        {
            var m = reading.Metrics[i];
            string difference = "No comparison";
            if (reference?.Metrics[i].Value is double prior && m.Value is double value)
            {
                double delta = value - prior;
                bool better = m.Unit == "ms" ? delta < 0 : delta > 0;
                difference = Math.Abs(delta) < 0.005 ? "Unchanged" :
                    $"{(delta > 0 ? "+" : "−")}{Number(Math.Abs(delta))} {m.Unit}\n{(better ? "Improved" : "Worse")}";
            }
            table.Children.Add(Line($"{m.Name} · {m.Unit}", Value(m, reading.Plan),
                reference == null ? null : Value(reference.Metrics[i], reference.Plan), difference));
        }
        return table;
    }

    private void UpdateDial()
    {
        if (shown == null) return;
        var metric = shown.Metrics[direction.SelectedIndex == 1 ? 1 : 0];
        dial.Maximum = GraphScale(shown);
        dial.Value = metric.Value ?? 0;
        dialValue.Text = Value(metric, shown.Plan);
        AutomationProperties.SetName(dial, $"{metric.Name}: {dialValue.Text} Mbps");
    }

    private async Task LoadHistoryAsync()
    {
        var result = (await CallAsync(new { op = "history" })).Deserialize<History>(JsonSerializerOptions.Web)
            ?? throw new InvalidDataException("History unavailable.");
        var previous = saved.ElementAtOrDefault(history.SelectedIndex);
        ShowHistoryHealth(result.Problem);
        saved = result.Entries;
        baseline = saved.FirstOrDefault(item => SameReading(item, baseline));
        repair.Visibility = ShowIf(result.Problem != null);
        historyEmpty.Visibility = ShowIf(saved.Length == 0 && result.Problem == null);
        history.Visibility = historyActions.Visibility = ShowIf(saved.Length != 0);
        historyNote.Text = result.Problem ?? (saved.Length == 0
            ? "The newest 100 completed results stay on this PC."
            : $"{saved.Length} of 100 saved. Set a baseline, then select another test to compare.");
        history.ItemsSource = saved.Select(HistoryRow).ToArray();
        history.SelectedIndex = saved.Length == 0 ? -1 : Math.Max(0, Array.FindIndex(saved, item => SameReading(item, previous)));
        Compare();
    }

    private void Compare()
    {
        comparison.Children.Clear();
        var selected = saved.ElementAtOrDefault(history.SelectedIndex);
        comparison.Visibility = ShowIf(selected != null);
        if (selected == null) return;
        var reference = selected == baseline ? null : baseline;
        var panel = Stack(Heading($"{selected.Plan.Profile} · {selected.Time} UTC"),
            Hint(baseline == null ? "Set this test as a baseline to see signed differences." :
                reference == null ? "Baseline pinned. Select another test to compare." :
                $"Compared with {baseline.Plan.Profile} at {baseline.Time} UTC. Higher rates and lower latency or jitter are usually better."),
            CompareMetrics(selected, reference), Latencies(selected));
        if (reference != null && reference.Plan != selected.Plan)
            panel.Children.Add(Hint("Different test settings. Compare matching profiles and upload choices for a fairer result."));
        comparison.Children.Add(RustyUi.Pair(Card(panel), Card(RequestGraph(selected)), 810, 1.12));
    }

    private async Task ClearAsync()
    {
        if (running || writing || reviewing) { Notify("Wait for the current action to finish."); return; }
        if (saved.Length == 0 || !await ConfirmAsync("Clear internet history?",
            $"Remove all {saved.Length} saved internet tests and dismiss the current result on Internet. LAN results and exports will not change." +
            (unsaved ? "\n\nThis also discards your unsaved session-only result." : ""), "Clear all")) return;
        writing = true;
        try
        {
            await CallAsync(new { op = "clear", confirmed = true });
            baseline = null;
            await RequestStateAsync("state");
            await LoadHistoryAsync();
            Notify("Internet history cleared.");
        }
        finally { writing = false; }
    }

    private async Task ExportAsync()
    {
        if (running || writing || reviewing) { Notify("Finish the current action before exporting."); return; }
        writing = true;
        try
        {
            await LoadHistoryAsync();
            if (saved.Length == 0) { Notify("No saved tests to export."); return; }
            string name = csvName.Text.Trim();
            if (name.Length == 0) name = $"Rusty Speed Test {DateTime.Now:yyyyMMdd-HHmmss}.csv";
            if (!name.EndsWith(".csv", StringComparison.OrdinalIgnoreCase)) name += ".csv";
            if (await OpenFolderAsync() is not string folder) return;
            string? path = (await CallAsync(new { op = "export", folder, name })).GetString();
            Notify($"Saved {path}", InfoBarSeverity.Success);
        }
        finally { writing = false; }
    }

    partial void OnPreviewClosed()
    {
        testTimer.Stop();
        localTimer.Stop();
    }
}
