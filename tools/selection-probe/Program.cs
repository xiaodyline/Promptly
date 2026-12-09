using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Windows.Automation;
using System.Windows.Automation.Text;
using System.Windows.Forms;

// 只输出测试状态；实际选区和剪贴板内容不会写入终端或文件。
internal static class Program
{
    private const string SafeTargetMarker = "PROMPTLY_SAFE_TARGET";
    private const int WorkerTimeoutMilliseconds = 6000;

    [DllImport("user32.dll")]
    private static extern IntPtr GetForegroundWindow();

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);

    [DllImport("user32.dll")]
    private static extern uint GetClipboardSequenceNumber();

    [DllImport("kernel32.dll")]
    private static extern uint SetErrorMode(uint mode);

    // 主进程只负责倒计时和安全兜底；UI Automation 在单独进程中运行。
    [STAThread]
    private static int Main(string[] args)
    {
        Console.OutputEncoding = new UTF8Encoding(false);
        if (args.Length == 1 && args[0] == "--self-test") return SelfTest();
        if (args.Length == 3 && args[0] == "--worker")
        {
            long rawWindow;
            if (!Int64.TryParse(args[2], out rawWindow)) return 2;
            return RunWorker(args[1], new IntPtr(rawWindow));
        }

        string testCase = args.Length > 0 ? args[0].ToLowerInvariant() : "single";
        string expected = ExpectedText(testCase);
        if (expected == null)
        {
            Console.WriteLine("用法：SelectionProbe.exe single | multi | empty");
            return 2;
        }

        Console.WriteLine("测试: " + testCase);
        Console.WriteLine("请在 30 秒内切回 Codex App 并选中测试文字，保持该窗口在最前面直至倒计时结束。");
        for (int seconds = 30; seconds > 0; seconds--)
        {
            Console.Write("\r剩余 {0,2} 秒 ", seconds);
            Thread.Sleep(1000);
        }
        Console.WriteLine();

        IntPtr foreground = GetForegroundWindow();
        if (foreground == IntPtr.Zero)
        {
            Console.WriteLine("没有可用的前台窗口，停止读取。");
            return 1;
        }
        uint foregroundPid;
        GetWindowThreadProcessId(foreground, out foregroundPid);
        string processName;
        try { processName = Process.GetProcessById((int)foregroundPid).ProcessName; }
        catch { processName = "无法读取"; }
        Console.WriteLine("前台进程: " + processName);
        if (IsTerminal(processName) || processName == "无法读取")
        {
            Console.WriteLine("当前前台是终端，未读取选区或剪贴板；请重新运行并在倒计时结束时保持 Codex App 在前台。");
            return 1;
        }
        Console.WriteLine("剪贴板序列号可用: " + (GetClipboardSequenceNumber() != 0));

        ProcessStartInfo info = new ProcessStartInfo();
        info.FileName = Process.GetCurrentProcess().MainModule.FileName;
        info.Arguments = "--worker " + testCase + " " + foreground.ToInt64();
        info.UseShellExecute = false;
        info.CreateNoWindow = true;
        info.RedirectStandardOutput = true;
        info.RedirectStandardError = true;
        info.StandardOutputEncoding = Encoding.UTF8;
        info.StandardErrorEncoding = Encoding.UTF8;

        string output;
        int workerExit;
        using (Process worker = Process.Start(info))
        {
            // 将可能崩溃或卡住的可访问性提供程序限制在子进程内。
            if (!worker.WaitForExit(WorkerTimeoutMilliseconds))
            {
                worker.Kill();
                worker.WaitForExit();
                Console.WriteLine("选区读取超时；未读取剪贴板，无法确认目标是否受保护。");
                return 1;
            }
            output = worker.StandardOutput.ReadToEnd();
            workerExit = worker.ExitCode;
        }

        bool safeTarget = output.Contains(SafeTargetMarker);
        Console.Write(output.Replace(SafeTargetMarker + Environment.NewLine, ""));
        if (workerExit != 0)
            Console.WriteLine("选区读取子进程异常退出，退出码: " + workerExit);

        // 若目标保护状态或焦点归属不明，不使用剪贴板兜底。
        if (workerExit != 0 || !safeTarget || GetForegroundWindow() != foreground)
        {
            Console.WriteLine("选区读取异常、目标状态无法确认或前台窗口已变化，未读取剪贴板。");
            return 1;
        }

        try
        {
            bool textAvailable = Clipboard.ContainsText();
            Console.WriteLine("剪贴板包含文本: " + textAvailable);
            if (textAvailable)
            {
                string clip = Normalize(Clipboard.GetText());
                Console.WriteLine("剪贴板与测试文本匹配: " + (clip == expected));
            }
        }
        catch (ExternalException)
        {
            Console.WriteLine("剪贴板正被占用或不可读。");
            return 1;
        }
        return workerExit == 0 ? 0 : 1;
    }

    // 子进程检查目标和受保护属性，再尝试读取固定长度内的选区。
    private static int RunWorker(string testCase, IntPtr foreground)
    {
        SetErrorMode(0x0001 | 0x0002);
        string expected = ExpectedText(testCase);
        if (expected == null || foreground == IntPtr.Zero || GetForegroundWindow() != foreground) return 2;
        try
        {
            AutomationElement focused = AutomationElement.FocusedElement;
            if (focused == null) { Console.WriteLine("焦点: 不可用"); return 1; }
            bool isPassword = focused.Current.IsPassword;
            Console.WriteLine("受保护字段: " + isPassword);
            if (isPassword) { Console.WriteLine("已停止：不读取密码字段或剪贴板。"); return 1; }

            // 跨进程控件的 PID 不一定与窗口相同，因此沿父链核对窗口句柄。
            AutomationElement current = focused;
            bool belongs = false;
            while (current != null)
            {
                if (current.Current.NativeWindowHandle == foreground.ToInt64()) { belongs = true; break; }
                current = TreeWalker.RawViewWalker.GetParent(current);
            }
            Console.WriteLine("焦点属于前台窗口: " + belongs);
            if (!belongs || GetForegroundWindow() != foreground)
            {
                Console.WriteLine("无法确认目标，停止读取。");
                return 1;
            }

        // 父进程仅在完整读取成功且目标仍为前台时，才读取剪贴板。
            Console.WriteLine(SafeTargetMarker);
            Console.Out.Flush();
            object value;
            bool supports = focused.TryGetCurrentPattern(TextPattern.Pattern, out value);
            Console.WriteLine("支持 TextPattern: " + supports);
            if (!supports) return 0;
            TextPatternRange[] ranges = ((TextPattern)value).GetSelection();
            string selected = ranges != null && ranges.Length == 1 ? ranges[0].GetText(4096) : "";
            selected = Normalize(selected);
            Console.WriteLine("选区数量: " + (ranges == null ? 0 : ranges.Length));
            Console.WriteLine("选区与测试文本匹配: " + (selected == expected));
            Console.WriteLine("选区字符数: " + selected.Length);
            return 0;
        }
        catch (Exception error)
        {
            Console.WriteLine("选区读取失败: " + error.GetType().Name);
            return 1;
        }
    }

    private static bool IsTerminal(string processName)
    {
        string name = processName.ToLowerInvariant();
        return name == "windowsterminal" || name == "powershell" || name == "pwsh" || name == "cmd" || name == "openconsole" || name == "conhost";
    }

    private static string ExpectedText(string testCase)
    {
        if (testCase == "single") return "Promptly 测试 ABC 123";
        if (testCase == "multi") return "Promptly 第一行\n第二行 ABC 123";
        if (testCase == "empty") return "";
        return null;
    }

    private static string Normalize(string text)
    {
        return (text ?? "").Replace("\r\n", "\n").Replace("\r", "\n");
    }

    // 无需访问桌面或剪贴板即可验证输入、终端保护及文本归一化。
    private static int SelfTest()
    {
        bool passed = IsTerminal("WindowsTerminal") && IsTerminal("pwsh") &&
            !IsTerminal("Codex") && ExpectedText("single") == "Promptly 测试 ABC 123" &&
            ExpectedText("invalid") == null && Normalize("第一行\r\n第二行") == "第一行\n第二行";
        ProcessStartInfo info = new ProcessStartInfo();
        info.FileName = Process.GetCurrentProcess().MainModule.FileName;
        info.Arguments = "--worker single 0";
        info.UseShellExecute = false;
        info.CreateNoWindow = true;
        using (Process worker = Process.Start(info))
        {
            if (!worker.WaitForExit(WorkerTimeoutMilliseconds))
            {
                worker.Kill();
                worker.WaitForExit();
                passed = false;
            }
            else passed = passed && worker.ExitCode == 2;
        }
        Console.WriteLine(passed ? "探针自检通过。" : "探针自检失败。");
        return passed ? 0 : 1;
    }
}
