using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly ComboBox roomDevice = new()
    {
        Header = "Test device", PlaceholderText = "No connected devices", HorizontalAlignment = HorizontalAlignment.Stretch
    };
    private readonly TextBox roomName = new() { MaxLength = 32, PlaceholderText = "e.g. Kitchen" };
    private readonly ToggleButton[] mapSquares = new ToggleButton[9];
    private readonly TextBlock coverageHint = Hint("");
    private readonly TextBlock roomNote = Hint("");
    private readonly TextBlock roomStatus = Text("");
    private readonly Panel roomStart = RustyUi.Toolbar(), roomCancel = RustyUi.Toolbar(), roomHistory = RustyUi.Toolbar();
    private int roomCell;

    private void AddCoveragePage()
    {
        var grid = new Grid { ColumnSpacing = 8, RowSpacing = 8 };
        for (int i = 0; i < 3; i++)
        {
            grid.ColumnDefinitions.Add(new ColumnDefinition());
            grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        }
        for (int i = 0; i < mapSquares.Length; i++)
        {
            int cell = i;
            var square = new ToggleButton
            {
                HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch,
                MinHeight = 92, Padding = new(10), CornerRadius = new(8)
            };
            square.Click += (_, _) => SelectRoom(cell);
            Grid.SetRow(square, i / 3);
            Grid.SetColumn(square, i % 3);
            grid.Children.Add(square);
            mapSquares[i] = square;
        }
        roomDevice.SelectionChanged += (_, _) => UpdateRoomActions();
        roomStart.Children.Add(ActionButton("Test room", TestRoomAsync, true));
        roomCancel.Children.Add(ActionButton("Cancel tests", () => LocalCommandAsync("lan_cancel")));
        roomHistory.Children.Add(ActionButton("Square history", () =>
        {
            historyDevice.SelectedIndex = 0;
            historySquare.SelectedIndex = roomCell + 1;
            OpenHistory(true);
            return Task.CompletedTask;
        }));
        var introduction = Card(Stack(Heading("Compare Wi-Fi from room to room"),
            Text("Leave one PC on Ethernet. Pair a phone, then select a square and name the room on either screen. Stand still during each test."),
            Hint("The map uses positions you choose, not location tracking or signal strength. Reuse the same device and square to compare visits.")));
        var map = Card(Stack(Heading("Room map · Download Mbps"), coverageHint, grid));
        var controls = Card(Stack(Heading("Measure a room"), roomDevice, roomName,
            RustyUi.Toolbar(roomStart, roomCancel, ActionButton("Local network", () =>
            {
                GoTo(LocalPage);
                return Task.CompletedTask;
            })), roomStatus, RustyUi.Inset(Stack(roomNote, roomHistory))));
        DrawCoverage();
        SelectRoom(0);
        AddPage("Wi-Fi coverage", "\uE701", SpeedPage(introduction,
            RustyUi.Pair(map, controls, 785, 1.55)), LoadLocalAsync,
            RustyUi.Toolbar(ActionButton("LAN history", () => { OpenHistory(true); return Task.CompletedTask; })));
    }

    private void UpdateRoomActions()
    {
        bool busy = localSession?.Busy == true;
        var current = peers.ElementAtOrDefault(roomDevice.SelectedIndex);
        roomStart.Visibility = ShowIf(!busy && current?.Status == "Ready");
        roomCancel.Visibility = ShowIf(busy);
        roomStatus.Text = localSession == null ? "Start a local session first." :
            peers.Length == 0 ? "Connect another device or use Pair phone on Local network." :
            current?.Status == "Busy" && !busy ? "This device is busy. Choose another or wait." : localStatus.Text;
    }

    private Task TestRoomAsync()
    {
        if (peers.ElementAtOrDefault(roomDevice.SelectedIndex) is not { Status: "Ready" } peer)
        {
            Notify("Choose a ready device on the same network.");
            return Task.CompletedTask;
        }
        string name = roomName.Text.Trim();
        if (name.Length == 0)
        {
            Notify("Name the room before starting the test.");
            roomName.Focus(FocusState.Programmatic);
            return Task.CompletedTask;
        }
        return LocalCommandAsync("lan_test", peer.Id, new Room(name, roomCell));
    }

    private void SelectRoom(int cell)
    {
        roomCell = cell;
        for (int i = 0; i < mapSquares.Length; i++) mapSquares[i].IsChecked = i == cell;
        roomName.Header = $"Room name · Square {cell + 1}";
        roomName.Text = localRows.FirstOrDefault(row => row.Room?.Cell == cell)?.Room?.Name ?? "";
        DescribeRoom();
    }

    private void DescribeRoom()
    {
        var latest = localRows.FirstOrDefault(row => row.Room?.Cell == roomCell);
        roomHistory.Visibility = ShowIf(latest != null);
        if (latest?.Metrics is not { } values)
        {
            roomNote.Text = "No result here yet. A completed room test fills this square.";
            return;
        }
        var previous = localRows.SkipWhile(row => row != latest).Skip(1)
            .FirstOrDefault(row => row.Room == latest.Room && row.Device == latest.Device);
        string ValueAt(int i) => values[i] is double n ? Number(n) : "—";
        roomNote.Text = $"{latest.Room!.Name} · {latest.Device.Name}\n{latest.Time} UTC\n" +
            $"↓ {ValueAt(0)}   ↑ {ValueAt(1)} Mbps\nIdle {ValueAt(2)} ms · Loaded {ValueAt(4)} ms\n" +
            $"Jitter {ValueAt(3)} ms · {(latest.Saved ? "Saved" : "Session only")}";
        if (previous?.Metrics?[0] is double before && values[0] is double current)
            roomNote.Text += $"\n{current - before:+0.##;-0.##;0} Mbps since the previous visit.";
    }

    private void DrawCoverage()
    {
        var latest = localRows.Where(row => row.Room != null).DistinctBy(row => row.Room!.Cell).ToArray();
        double best = latest.Select(row => row.Metrics?[0] ?? 0).DefaultIfEmpty().Max();
        coverageHint.Text = latest.Length == 0 ? "Pick a square for your first measurement." :
            $"{latest.Length} of 9 rooms · Bars compare the latest readings with the fastest ({Number(best)} Mbps).";
        for (int i = 0; i < mapSquares.Length; i++)
        {
            var square = mapSquares[i];
            var entry = latest.FirstOrDefault(row => row.Room!.Cell == i);
            string title = entry?.Room?.Name ?? $"Square {i + 1}";
            double? speed = entry?.Metrics?[0];
            string text = speed is double value ? Number(value) : "—";
            var label = RustyUi.Cell(text);
            label.FontSize = 19;
            var bar = new ProgressBar { Maximum = 1, Value = best > 0 ? (speed ?? 0) / best : 0 };
            square.Content = Stack(RustyUi.Cell(title), label, bar);
            string detail = entry == null ? $"{title}, no tests" : $"{title}, {entry.Device.Name}, {text} Mbps";
            AutomationProperties.SetName(square, detail);
            ToolTipService.SetToolTip(square, detail);
        }
        if (roomName.Text.Length == 0 && roomName.FocusState == FocusState.Unfocused)
            roomName.Text = latest.FirstOrDefault(row => row.Room!.Cell == roomCell)?.Room?.Name ?? "";
        DescribeRoom();
    }
}
