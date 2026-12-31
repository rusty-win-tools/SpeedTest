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

    private static StackPanel RequestGraph(Reading reading)
    {
        var plot = new Canvas { Height = 126, Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent) };
        var samples = new ComboBox { MinWidth = 114, VerticalAlignment = VerticalAlignment.Top };
        var detail = Text("");
        var tip = new ToolTip();
        double max = GraphScale(reading);
        string series = reading.Plan.Upload ? "↓ Download (solid)   ↑ Upload (dashed)" : "↓ Download only";
        var panel = new StackPanel { Spacing = 6, Children =
        {
            Heading("Mbps per request"), Text($"{series}   ·   0 – {Number(max)} Mbps")
        } };
        if (reading.Down.Length == 0)
        {
            panel.Children.Add(Text("Waiting for completed payload requests…"));
            return panel;
        }

        string Describe(int index)
        {
            static string Format(Rate sample) =>
                $"{Number(sample.Mbps)} Mbps · {sample.Bytes:N0} bytes in {Number(sample.Milliseconds)} ms";
            string value = $"↓ {Format(reading.Down[index])}";
            if (index < reading.Up.Length) value += $"\n↑ {Format(reading.Up[index])}";
            return value;
        }

        var accent = (Brush)Application.Current.Resources["PreviewAccent"];
        int rounds = reading.Plan.Rounds;
        plot.SizeChanged += (_, _) =>
        {
            plot.Children.Clear();
            double width = Math.Max(1, plot.ActualWidth - 24);
            double X(int index) => 12 + index * width / (rounds - 1);
            foreach (double y in new[] { 6d, 52d, 98d })
                plot.Children.Add(new Line { X1 = 12, Y1 = y, X2 = width + 12, Y2 = y, Stroke = detail.Foreground, Opacity = 0.18 });
            for (int i = 0; i < rounds; i++)
            {
                var label = Caption((i + 1).ToString());
                Canvas.SetLeft(label, X(i) - 4);
                Canvas.SetTop(label, 104);
                plot.Children.Add(label);
            }
            void Draw(Rate[] values, Brush brush, bool dashed)
            {
                var line = new Polyline { Points = new PointCollection(), Stroke = brush, StrokeThickness = 2.4 };
                if (dashed) line.StrokeDashArray = new DoubleCollection { 3, 2 };
                plot.Children.Add(line);
                for (int i = 0; i < values.Length; i++)
                {
                    var at = new Point(X(i), 98 - 92 * values[i].Mbps / max);
                    line.Points.Add(at);
                    var dot = new Ellipse { Width = 8, Height = 8, Fill = brush };
                    Canvas.SetLeft(dot, at.X - 4);
                    Canvas.SetTop(dot, at.Y - 4);
                    plot.Children.Add(dot);
                }
            }
            Draw(reading.Down, accent, false);
            Draw(reading.Up, detail.Foreground, true);
        };
        ToolTipService.SetToolTip(plot, tip);
        plot.PointerMoved += (_, args) =>
        {
            double offset = (args.GetCurrentPoint(plot).Position.X - 12) / Math.Max(1, plot.ActualWidth - 24);
            int index = (int)Math.Round(Math.Clamp(offset, 0, 1) * (rounds - 1));
            tip.Content = $"Request {index + 1}\n" + (index < reading.Down.Length ? Describe(index) : "No sample yet.");
        };
        AutomationProperties.SetName(plot, $"Individual requests. {series}, in Mbps.");
        AutomationProperties.SetName(samples, "Inspect payload request");
        samples.ItemsSource = Enumerable.Range(1, reading.Down.Length).Select(i => $"Request {i}").ToArray();
        samples.SelectionChanged += (_, _) =>
        {
            if (samples.SelectedIndex >= 0) detail.Text = Describe(samples.SelectedIndex);
        };
        samples.SelectedIndex = (reading.Up.Length > 0 ? reading.Up.Length : reading.Down.Length) - 1;
        panel.Children.Add(plot);
        var selection = new Grid { ColumnSpacing = 10, ColumnDefinitions =
        {
            new ColumnDefinition { Width = GridLength.Auto }, new ColumnDefinition()
        } };
        selection.Children.Add(samples);
        Grid.SetColumn(detail, 1);
        selection.Children.Add(detail);
        panel.Children.Add(selection);
        return panel;
    }

    private ScrollViewer BuildMethod()
    {
        static Border Section(string title, string description) => Card(new StackPanel
        {
            Spacing = 8, Children = { Heading(title), Text(description) }
        });
        return SpeedPage(
            Card(new StackPanel { Spacing = 8, Children =
            {
                Heading("One approved test at a time"),
                Text("Each run contacts only https://speed.cloudflare.com using direct HTTPS. No background tests, custom servers, redirects, automatic retries, tracking IDs or cookies."),
                planTable,
                Text("Maximum payloads use decimal MB. Replies, DNS, TLS, headers and retransmissions add traffic and may incur charges. Cancel stops remaining work, not traffic already sent.")
            } }),
            Section("Latency and jitter", "One zero-byte GET warms up the connection. The median time for six more zero-byte GETs is latency. Jitter is the average absolute change between consecutive requests. Both include server time; neither is an ICMP ping."),
            Section("Reading the graph", "The download requests run in sequence, then the optional generated upload requests. Checked download bytes and acknowledged uploads count. The gauge divides payload bits by total request time, not by the mean of the plotted rates. Hover or select a request to inspect its size and timing."),
            Section("Fair comparisons", "Pause other transfers and compare profiles under similar conditions. Wi-Fi, VPNs, congestion and server distance can change results. This single-stream test need not reach a multi-stream line rate."),
            Section("Privacy and storage", "Cloudflare sees your public IP and timing and may log requests. No personal files, history, accounts or device identifiers are submitted. Local history keeps at most 100 completed results, including UTC times, settings and timings. CSV exports are unencrypted and separate from history."),
            Section("If a test fails", "Connect timeout: 8 seconds. Stalled read: 12 seconds. Each request: 30 seconds. Entire test: 120 seconds. Direct connections may be blocked where a proxy is required. Try Quick with upload off. Incomplete tests are never saved."),
            Section("Keyboard", "Ctrl+Enter reviews the test. Esc cancels or dismisses. Ctrl+H opens History. Ctrl+E exports saved tests. Ctrl+B toggles the sidebar."));
    }
}
