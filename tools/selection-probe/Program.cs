using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Automation;
using System.Windows.Automation.Text;
using System.Windows.Forms;

// 由用户手动运行的只读诊断工具；不会输出实际选区或剪贴板内容。
internal static class Program
{
    [DllImport("user32.dll")]
    private static extern IntPtr GetForegroundWindow();

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);

    [DllImport("user32.dll")]
    private static extern uint GetClipboardSequenceNumber();

    // 等待用户切回目标应用并选中测试文本，再读取前台焦点的可访问性状态。
    [STAThread]
    private static int Main(string[] args)
    {
        string testCase = args.Length > 0 ? args[0].ToLowerInvariant() : "single";
        string expected;
        if (testCase == "single") expected = "Promptly 测试 ABC 123";
        else if (testCase == "multi") expected = "Promptly 第一行\n第二行 ABC 123";
        else if (testCase == "empty") expected = "";
        else
        {
            Console.WriteLine("用法：SelectionProbe.exe single | multi | empty");
            return 2;
        }

        Console.WriteLine("测试: " + testCase);
        Console.WriteLine("请在 15 秒内切到目标应用并完成选区操作；本工具只输出状态和匹配结果。");
        for (int seconds = 15; seconds > 0; seconds--)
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
        Console.WriteLine("剪贴板序列号可用: " + (GetClipboardSequenceNumber() != 0));

        try
        {
            AutomationElement focused = AutomationElement.FocusedElement;
            if (focused == null)
            {
                Console.WriteLine("焦点: 不可用");
                return 1;
            }

            // 受保护字段不读取选区或剪贴板，以免泄露敏感数据。
            bool isPassword = focused.Current.IsPassword;
            Console.WriteLine("受保护字段: " + isPassword);
            if (isPassword)
            {
                Console.WriteLine("已停止：不读取密码字段或剪贴板。");
                return 0;
            }

            // 焦点可能来自子进程；沿可访问性父链确认它属于触发时的前台窗口。
            AutomationElement current = focused;
            bool belongs = false;
            while (current != null)
            {
                if (current.Current.NativeWindowHandle == foreground.ToInt64()) { belongs = true; break; }
                current = TreeWalker.RawViewWalker.GetParent(current);
            }
            Console.WriteLine("焦点属于前台窗口: " + belongs);
            if (!belongs)
            {
                Console.WriteLine("无法确认目标，停止读取。");
                return 1;
            }

            object value;
            bool supports = focused.TryGetCurrentPattern(TextPattern.Pattern, out value);
            Console.WriteLine("支持 TextPattern: " + supports);
            if (supports)
            {
                TextPatternRange[] ranges = ((TextPattern)value).GetSelection();
                string selected = ranges != null && ranges.Length == 1 ? ranges[0].GetText(-1) : "";
                selected = selected.Replace("\r\n", "\n").Replace("\r", "\n");
                Console.WriteLine("选区数量: " + (ranges == null ? 0 : ranges.Length));
                Console.WriteLine("选区与测试文本匹配: " + (selected == expected));
                Console.WriteLine("选区字符数: " + selected.Length);
            }

            try
            {
                bool textAvailable = Clipboard.ContainsText();
                Console.WriteLine("剪贴板包含文本: " + textAvailable);
                if (textAvailable)
                {
                    string clip = Clipboard.GetText().Replace("\r\n", "\n").Replace("\r", "\n");
                    Console.WriteLine("剪贴板与测试文本匹配: " + (clip == expected));
                }
            }
            catch (ExternalException)
            {
                Console.WriteLine("剪贴板正被占用或不可读。");
            }
            return 0;
        }
        catch (Exception error)
        {
            Console.WriteLine("诊断未完成: " + error.GetType().Name);
            return 1;
        }
    }
}
