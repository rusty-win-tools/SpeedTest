using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.Storage;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed record Plan(string Profile, bool Upload, int Requests, int Rounds, string Down, string Up, int DownBytes, int UpBytes);
    private sealed record ReviewResponse(long Review, Plan Plan, string Origin, bool Save);
    private sealed record Metric(string Name, string Unit, double? Value);
    private sealed record Rate(double Mbps, int Bytes, double Milliseconds);
    private sealed record Reading(string? Time, Plan Plan, Metric[] Metrics, Rate[] Down, Rate[] Up, double[] Latencies);
    private sealed record TestState(bool Running, string Stage, string Detail, double Progress, Reading? Reading, bool CanSave, string? Warning, bool FocusUpload);
    private sealed record History(string? Problem, Reading[] Entries);

    private readonly DispatcherTimer testTimer = new() { Interval = TimeSpan.FromMilliseconds(250) };
    private readonly ComboBox profile = new() { MinWidth = 130, IsEnabled = false };
    private readonly CheckBox upload = new() { Content = "Include upload", IsChecked = true };
    private readonly CheckBox remember = new() { Content = "Save locally", IsChecked = true };
    private readonly InfoBar storageWarning = new()
    {
        Severity = InfoBarSeverity.Warning, IsClosable = false, Title = "Local history unavailable",
        Message = "Tests can still run in this window. Repair the history file before saving results."
    };
    private readonly TextBlock budget = Text("Loading profiles…");
    private readonly TextBlock stage = Heading("Ready");
    private readonly TextBlock detail = Text("No traffic until you confirm a test. Pause other transfers for a cleaner measurement.");
    private readonly ProgressBar progress = new() { Maximum = 1 };
    private readonly StackPanel live = new() { Spacing = 10 };
    private readonly StackPanel reviewAction = Bar();
    private readonly StackPanel cancelAction = Bar();
    private readonly StackPanel saveAction = Bar();
    private readonly ProgressRing dial = new() { Height = 148, Width = 148, IsIndeterminate = false, IsActive = true };
    private readonly TextBlock dialValue = Heading("—");
    private readonly ComboBox direction = new() { ItemsSource = new[] { "Download", "Upload" }, SelectedIndex = 0, HorizontalAlignment = HorizontalAlignment.Center };
    private readonly StackPanel requests = new() { Spacing = 6 };
    private readonly ListView history = new() { MaxHeight = 210 };
    private readonly StackPanel comparison = new() { Spacing = 10 };
    private readonly TextBlock historyNote = Text("Reading local history…");
    private readonly Grid historyPage = new();
    private readonly StackPanel repair = Bar();
    private readonly StackPanel historyActions = Bar();
    private readonly TextBox csvName = new()
    {
        Header = "New CSV name (optional)", PlaceholderText = "Rusty Speed Test with the current date and time", MaxLength = 160
    };
    private readonly StackPanel planTable = new() { Spacing = 6 };
    private Plan[] plans = [];
    private Reading[] saved = [];
    private Reading? baseline, shown;
    private bool running, reviewing, polling, writing, unsaved;

    private static TextBlock Text(string value) => new() { Text = value, TextWrapping = TextWrapping.Wrap };
    private static StackPanel Bar(params UIElement[] items)
    {
        var panel = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 12 };
        foreach (var item in items) panel.Children.Add(item);
        return panel;
    }
    private static ScrollViewer SpeedPage(params UIElement[] items)
    {
        var panel = new StackPanel { Spacing = 12, Padding = new(0, 0, 12, 18) };
        foreach (var item in items) panel.Children.Add(item);
        return new ScrollViewer { Content = panel };
    }

    private void BuildPages()
    {
        CanClosePreviewAsync = async () =>
        {
            if (reviewing || writing) return false;
            if (running) return await ConfirmAsync("Stop this test and close?",
                "An incomplete test won’t be saved. Data already transferred may still count toward your plan.", "Stop and close");
            return !unsaved || await ConfirmAsync("Discard this session-only result?",
                "Choose Cancel and then Save locally on Test to keep it. Repair History first if unavailable.", "Discard and close");
        };
        AutomationProperties.SetName(profile, "Test profile");
        AutomationProperties.SetName(direction, "Gauge direction");
        AutomationProperties.SetName(progress, "Test progress");
        AutomationProperties.SetName(history, "Saved tests, newest first");
        storageWarning.ActionButton = ActionButton("Open history", () => { GoTo(1); return Task.CompletedTask; });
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
        AddAccelerator(VirtualKey.Enter, VirtualKeyModifiers.Control, async () => await GuardAsync(ReviewAsync));
        AddAccelerator(VirtualKey.Escape, VirtualKeyModifiers.None, async () =>
        {
            if (running) await GuardAsync(() => RequestStateAsync("cancel"));
        });
        AddAccelerator(VirtualKey.H, VirtualKeyModifiers.Control, () => GoTo(1));
        AddAccelerator(VirtualKey.E, VirtualKeyModifiers.Control, async () => await GuardAsync(ExportAsync));
        reviewAction.Children.Add(ActionButton("Review test", ReviewAsync, true));
        cancelAction.Children.Add(ActionButton("Cancel test", () => RequestStateAsync("cancel")));
        saveAction.Children.Add(ActionButton("Save locally", async () =>
        {
            if (writing || reviewing || running) return;
            writing = true;
            try { await RequestStateAsync("save"); }
            finally { writing = false; }
        }));
        saveAction.Visibility = cancelAction.Visibility = Visibility.Collapsed;
        dialValue.FontSize = 23;
        dialValue.HorizontalAlignment = HorizontalAlignment.Center;
        var gauge = new Grid { Children = { dial, new StackPanel
        {
            VerticalAlignment = VerticalAlignment.Center,
            Children = { dialValue, new TextBlock { Text = "Mbps", HorizontalAlignment = HorizontalAlignment.Center } }
        } } };
        var graph = new Grid { ColumnSpacing = 28 };
        graph.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        graph.ColumnDefinitions.Add(new ColumnDefinition());
        graph.Children.Add(new StackPanel { Spacing = 8, Children = { gauge, direction } });
        Grid.SetColumn(requests, 1);
        graph.Children.Add(requests);
        requests.Children.Add(Text("Rates appear here after each completed payload request."));
        AddPage("Test", "\uEC4A", SpeedPage(
            Card(new StackPanel { Spacing = 8, Children =
            {
                Heading("Cloudflare   ·   speed.cloudflare.com"),
                Bar(profile, upload, remember), budget, storageWarning,
                Text("One direct HTTPS stream, with six timed latency samples after warm-up. Overhead and retransmissions add traffic. Data charges may apply.")
            } }),
            Card(new StackPanel { Spacing = 10, Children = { stage, detail, progress, live, saveAction } }),
            Card(graph)), LoadPlansAsync, Bar(reviewAction, cancelAction));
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
        historyPage.Children.Add(SpeedPage(
            Card(new StackPanel { Spacing = 8, Children =
            {
                Heading("Completed tests on this PC"), historyNote, repair, history, historyActions,
                ActionButton("Go to Test", () => { GoTo(0); return Task.CompletedTask; })
            } }), comparison,
            Card(new StackPanel { Spacing = 8, Children =
            {
                Heading("Export all saved tests"), csvName,
                Text("Choose a local folder for a new unencrypted CSV file. Clearing history won’t remove your exports."),
                ActionButton("Choose export folder…", ExportAsync)
            } })));
        AddPage("History", "\uE81C", historyPage, LoadHistoryAsync,
            Bar(ActionButton("Reload", LoadHistoryAsync), ActionButton("Export CSV…", ExportAsync)));
        AddPage("Method & privacy", "\uE946", BuildMethod(), LoadPlansAsync);
    }

    private async Task LoadPlansAsync()
    {
        if (plans.Length != 0) return;
        plans = (await CallAsync(new { op = "plans" })).Deserialize<Plan[]>(JsonSerializerOptions.Web) ?? [];
        profile.ItemsSource = plans.Select(p => p.Profile).Distinct().ToArray();
        profile.SelectedItem = "Standard";
        profile.IsEnabled = true;
        foreach (var item in plans.Where(item => item.Upload))
            planTable.Children.Add(Text($"{item.Profile}   ·   {item.Rounds} requests per direction   ·   ↓ {item.Down}   ↑ {item.Up} optional"));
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
        if (SelectedPlan() is Plan plan)
            budget.Text = $"{plan.Requests} requests   ·   Up to {plan.Down} download   ·   {(plan.Upload ? $"{plan.Up} synthetic upload" : "Upload off")}";
    }

    private async Task ReviewAsync()
    {
        if (running || reviewing || writing) return;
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
                (unsaved ? "\nStarting replaces the unsaved result on Test." : "");
            if (!await ConfirmAsync($"Run a {review.Plan.Profile} test?", text, "Connect and test"))
            {
                await CallAsync(new { op = "cancel" });
                return;
            }
            GoTo(0);
            direction.SelectedIndex = 0;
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
        if (wasRunning && !running && historyPage.Visibility == Visibility.Visible)
            await LoadHistoryAsync();
    }

    private void SetRunning(bool active)
    {
        running = active;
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
            requests.Children.Clear();
            requests.Children.Add(Text("Rates appear here after each completed payload request."));
            dial.Value = 0;
            dialValue.Text = "—";
            direction.SelectedIndex = 0;
            direction.IsEnabled = false;
            return;
        }
        bool changed = !SameReading(shown, test.Reading);
        shown = test.Reading;
        if (changed)
        {
            live.Children.Clear();
            live.Children.Add(Metrics(shown));
            live.Children.Add(Latencies(shown));
            requests.Children.Clear();
            requests.Children.Add(RequestGraph(shown));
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
    private static TextBlock Latencies(Reading reading) => Text("HTTPS latency (ms)   ·   " +
        (reading.Latencies.Length == 0 ? "Waiting for samples" : string.Join("   /   ", reading.Latencies.Select(Number))));

    private static Grid Metrics(Reading reading, Reading? reference = null)
    {
        var grid = new Grid { ColumnSpacing = 10 };
        for (int i = 0; i < reading.Metrics.Length; ++i)
        {
            grid.ColumnDefinitions.Add(new ColumnDefinition());
            var m = reading.Metrics[i];
            var item = new StackPanel { Spacing = 4, Children = { Caption($"{m.Name} · {m.Unit}"), Heading(Value(m, reading.Plan)) } };
            if (reference?.Metrics[i].Value is double prior && m.Value is double value)
            {
                double delta = value - prior;
                bool better = m.Unit == "ms" ? delta < 0 : delta > 0;
                item.Children.Add(Text(Math.Abs(delta) < 0.005 ? "Unchanged" :
                    $"{(delta > 0 ? "+" : "−")}{Number(Math.Abs(delta))} {m.Unit}\n{(better ? "Improved" : "Worse")}"));
            }
            else if (reference != null) item.Children.Add(Text("No comparison"));
            Grid.SetColumn(item, i);
            grid.Children.Add(item);
        }
        return grid;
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
        history.Visibility = historyActions.Visibility = ShowIf(saved.Length != 0);
        historyNote.Text = result.Problem ?? (saved.Length == 0
            ? "No saved results. Enable Save locally before testing or save a completed test from Test."
            : $"{saved.Length} of 100 saved. Set a baseline, then select another test to compare.");
        history.ItemsSource = saved.Select(r => $"{r.Time} UTC   ·   {r.Plan.Profile}   ·   ↓ {Value(r.Metrics[0], r.Plan)} Mbps   ·   ↑ {Value(r.Metrics[1], r.Plan)}" +
            $"   ·   Latency {Value(r.Metrics[2], r.Plan)} ms   ·   Jitter {Value(r.Metrics[3], r.Plan)} ms").ToArray();
        history.SelectedIndex = saved.Length == 0 ? -1 : Math.Max(0, Array.FindIndex(saved, item => SameReading(item, previous)));
        Compare();
    }

    private void Compare()
    {
        comparison.Children.Clear();
        if (saved.ElementAtOrDefault(history.SelectedIndex) is not Reading selected) return;
        var reference = selected == baseline ? null : baseline;
        var panel = new StackPanel { Spacing = 12, Children =
        {
            Heading($"{selected.Time} UTC   ·   {selected.Plan.Profile}"),
            Text(baseline == null ? "Select this result as a baseline to see signed differences." :
                reference == null ? "Baseline pinned. Select another test to compare." :
                $"Compared with {baseline.Plan.Profile} at {baseline.Time} UTC. Higher rates and lower latency or jitter are usually better."),
            Metrics(selected, reference), Latencies(selected)
        } };
        if (reference != null && reference.Plan != selected.Plan)
            panel.Children.Add(Text("Different test settings. Compare matching profiles and upload choices for a fairer result."));
        panel.Children.Add(RequestGraph(selected));
        comparison.Children.Add(Card(panel));
    }

    private async Task ClearAsync()
    {
        if (running || writing || reviewing) { Notify("Wait for the current action to finish."); return; }
        if (saved.Length == 0 || !await ConfirmAsync("Clear local history?",
            $"Remove all {saved.Length} saved tests and dismiss the current result on Test. Exported files will not change." +
            (unsaved ? "\n\nThis also discards your unsaved session-only result." : ""), "Clear all")) return;
        writing = true;
        try
        {
            await CallAsync(new { op = "clear", confirmed = true });
            baseline = null;
            await RequestStateAsync("state");
            await LoadHistoryAsync();
            Notify("Local history cleared.");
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

    partial void OnPreviewClosed() => testTimer.Stop();
}
