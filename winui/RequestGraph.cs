using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;
using Windows.Foundation;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private static double GraphScale(Reading reading)
    {
        double peak = reading.Down.Concat(reading.Up).Select(sample => sample.Mbps).DefaultIfEmpty(0).Max();
        if (peak <= 0) return 1;
        double unit = Math.Pow(10, Math.Floor(Math.Log10(peak)));
        return Math.Ceiling(peak / unit) * unit;
    }

    private static FrameworkElement RequestGraph(Reading reading, bool active = false, int? pinned = null,
        Action<int>? inspect = null)
    {
        if (reading.Down.Length == 0)
        {
            var empty = RustyUi.Empty("\uE9D9", "Request rates", active
                ? "Waiting for the first completed download. Latency probes don’t count toward throughput."
                : "No payload requests completed. Incomplete tests aren’t saved.");
            empty.Style = StyleFor("Inset");
            return empty;
        }
        var plot = new Canvas { Height = 150, Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent) };
        var samples = new ComboBox { HorizontalAlignment = HorizontalAlignment.Stretch };
        var detail = Stack();
        var tip = new ToolTip();
        double max = GraphScale(reading);
        string series = reading.Plan.Upload ? "↓ Download (solid)   ↑ Upload (dashed)" : "↓ Download only";
        var title = Heading("Mbps per request");
        var panel = Stack(RustyUi.Pair(title, samples, 325, 1.48), Hint($"{series}   ·   0 – {Number(max)} Mbps"),
            plot, detail);

        string Describe(int index)
        {
            static string Format(Rate sample) =>
                $"{Number(sample.Mbps)} Mbps · {sample.Bytes:N0} bytes in {Number(sample.Milliseconds)} ms";
            string value = $"↓ {Format(reading.Down[index])}";
            if (index < reading.Up.Length) value += $"\n↑ {Format(reading.Up[index])}";
            return value;
        }

        int rounds = reading.Plan.Rounds;
        int Nearest(double position)
        {
            double offset = (position - 12) / Math.Max(1, plot.ActualWidth - 24);
            return (int)Math.Round(Math.Clamp(offset, 0, 1) * (rounds - 1));
        }

        void DrawPlot()
        {
            plot.Children.Clear();
            if (plot.ActualWidth <= 24) return;
            var accent = (Brush)Application.Current.Resources["PreviewAccent"];
            double width = Math.Max(1, plot.ActualWidth - 24);
            double bottom = plot.Height - 25;
            double X(int index) => 12 + index * width / (rounds - 1);
            foreach (double y in new[] { 6d, (bottom + 6) / 2, bottom })
                plot.Children.Add(new Line { X1 = 12, Y1 = y, X2 = width + 12, Y2 = y, Stroke = title.Foreground, Opacity = 0.18 });
            for (int i = 0; i < rounds; i++)
            {
                var label = Caption((i + 1).ToString());
                Canvas.SetLeft(label, X(i) - 4);
                Canvas.SetTop(label, bottom + 6);
                plot.Children.Add(label);
            }
            double cursor = X(samples.SelectedIndex);
            plot.Children.Add(new Line { X1 = cursor, X2 = cursor, Y1 = 6, Y2 = bottom, Stroke = title.Foreground, Opacity = .35 });
            void Draw(Rate[] values, Brush brush, bool dashed)
            {
                var line = new Polyline { Points = new PointCollection(), Stroke = brush, StrokeThickness = 2.4 };
                if (dashed) line.StrokeDashArray = new DoubleCollection { 3, 2 };
                plot.Children.Add(line);
                for (int i = 0; i < values.Length; i++)
                {
                    var at = new Point(X(i), bottom - (bottom - 6) * values[i].Mbps / max);
                    line.Points.Add(at);
                    double radius = i == samples.SelectedIndex ? 5.5 : 3.5;
                    var dot = new Ellipse { Width = radius * 2, Height = radius * 2, Fill = brush };
                    Canvas.SetLeft(dot, at.X - radius);
                    Canvas.SetTop(dot, at.Y - radius);
                    plot.Children.Add(dot);
                }
            }
            Draw(reading.Down, accent, false);
            Draw(reading.Up, title.Foreground, true);
        }

        void ShowSample()
        {
            int index = samples.SelectedIndex;
            if (index < 0) return;
            static Grid Data(string direction, Rate? rate = null) =>
                RustyUi.Cells((RustyUi.Cell(direction, muted: rate == null), 1.18),
                    (RustyUi.Cell(rate == null ? "Mbps" : Number(rate.Mbps), true, rate == null), 1),
                    (RustyUi.Cell(rate == null ? "Bytes" : $"{rate.Bytes:N0}", true, rate == null), 1.3),
                    (RustyUi.Cell(rate == null ? "ms" : Number(rate.Milliseconds), true, rate == null), .88));
            detail.Children.Clear();
            detail.Children.Add(Data("Direction"));
            detail.Children.Add(Data("Download", reading.Down[index]));
            if (index < reading.Up.Length) detail.Children.Add(Data("Upload", reading.Up[index]));
            AutomationProperties.SetName(detail, Describe(index));
            DrawPlot();
        }

        plot.SizeChanged += (_, _) => DrawPlot();
        plot.ActualThemeChanged += (_, _) => DrawPlot();
        ToolTipService.SetToolTip(plot, tip);
        plot.PointerMoved += (_, args) =>
        {
            int index = Nearest(args.GetCurrentPoint(plot).Position.X);
            tip.Content = $"Request {index + 1}\n" + (index < reading.Down.Length ? Describe(index) : "No sample yet.");
        };
        plot.Tapped += (_, args) =>
        {
            int index = Nearest(args.GetPosition(plot).X);
            if (index < reading.Down.Length) samples.SelectedIndex = index;
        };
        AutomationProperties.SetName(plot, $"Individual requests. {series}, in Mbps.");
        AutomationProperties.SetName(samples, "Inspect payload request");
        samples.ItemsSource = Enumerable.Range(1, reading.Down.Length).Select(i => $"Request {i}").ToArray();
        int latest = (reading.Up.Length > 0 ? reading.Up.Length : reading.Down.Length) - 1;
        int selected = Math.Clamp(pinned ?? latest, 0, reading.Down.Length - 1);
        samples.SelectedIndex = selected;
        samples.SelectionChanged += (_, _) =>
        {
            if (samples.SelectedIndex < 0 || samples.SelectedIndex == selected) return;
            selected = samples.SelectedIndex;
            inspect?.Invoke(selected);
            ShowSample();
        };
        ShowSample();
        return panel;
    }

    private static Grid PlanRow(Plan? plan)
    {
        bool header = plan == null;
        return RustyUi.Cells((RustyUi.Cell(plan?.Profile ?? "Profile", muted: header), 1),
            (RustyUi.Cell(plan?.Rounds.ToString() ?? "Per direction", true, header), 1.2),
            (RustyUi.Cell(plan?.Down ?? "Download", true, header), 1.1),
            (RustyUi.Cell(plan?.Up ?? "Optional upload", true, header), 1.3));
    }

    private ScrollViewer BuildMethod()
    {
        static Border Section(string title, string description) => Card(Stack(Heading(title), Text(description)));
        static Grid Key(string key, string command) => RustyUi.Cells((RustyUi.Cell(key, muted: true), .85), (Text(command), 1.7));
        var scope = Card(Stack(Heading("Internet tests"),
            Text("Each approved internet test contacts only https://speed.cloudflare.com using direct HTTPS. No custom servers, redirects, automatic retries, tracking IDs or cookies. End local sharing before an internet test."),
            RustyUi.Inset(planTable),
            Hint("Payload requests per direction · Maximum payloads use decimal MB. Replies, DNS, TLS, headers and retransmissions add traffic and may incur charges. Cancel stops remaining work, not traffic already sent.")));
        return SpeedPage(scope, RustyUi.Tiles(new[]
        {
            Section("Latency and jitter", "One zero-byte GET warms up the connection. The median time for six more zero-byte GETs is latency. Jitter is the average absolute change between consecutive requests. Both include server time; neither is an ICMP ping."),
            Section("Reading the graph", "The download requests run in sequence, then the optional generated upload requests. Checked download bytes and acknowledged uploads count. The gauge divides payload bits by total request time, not by the mean of the plotted rates. Hover or select a request to inspect its size and timing."),
            Section("Fair comparisons", "Pause other transfers and compare profiles under similar conditions. Wi-Fi, VPNs, congestion and server distance can change results. This single-stream test need not reach a multi-stream line rate."),
            Section("Internet privacy", "Cloudflare sees your public IP and timing and may log requests. No personal files, history, accounts or device identifiers are submitted. Internet history keeps up to 100 completed tests, including UTC times, settings and timings."),
            Section("Local network", "On a trusted network, Start session advertises this device and accepts Rusty tests on the chosen private subnet for 30 minutes. Nothing goes to Cloudflare. Local HTTP is not encrypted. End session stops sharing and disconnects browsers."),
            Section("Local measurements", "Six 8 MiB transfers each way use generated data. Download is toward this PC, or toward the browser for paired phones. Idle is the median of six probes. Loaded is the median of probes sent alongside transfers. A large increase can indicate congestion."),
            Section("Wi-Fi coverage and history", "Assign rooms manually. The map compares the latest download per square, not signal strength or GPS. Save LAN history keeps up to 100 completed results with device names, room labels and timings, separate from internet history. History and CSV files are unencrypted. Clearing a history leaves exports intact."),
            Section("If a test fails", "Internet tests allow 8 seconds to connect, 12 seconds for a stalled read, 30 seconds per request and 120 seconds overall. LAN tests allow 20 seconds per request and 90 seconds per device. Check that both devices share a subnet and keep the phone page open. Incomplete tests are never saved."),
            Card(Stack(Heading("Keyboard"), Key("Ctrl+Enter", "Review internet test or test selected device or room"), Key("Esc", "Cancel or dismiss"),
                Key("Ctrl+H", "Open matching history"), Key("Ctrl+E", "Export results"), Key("Ctrl+B", "Toggle the sidebar")))
        }, 335, 2));
    }
}
