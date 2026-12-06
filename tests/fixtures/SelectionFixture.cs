// A synthetic copy-on-selection window for testing the Windows companion.
// It is not a terminal and does not access any user data.
using System;
using System.Drawing;
using System.Windows.Forms;

internal static class SelectionFixture
{
    [STAThread]
    private static void Main()
    {
        Application.EnableVisualStyles();
        var window = new Form { Text = "md-audio selection test", Width = 680, Height = 220,
                                StartPosition = FormStartPosition.CenterScreen };
        var text = new RichTextBox { Dock = DockStyle.Fill, ReadOnly = true,
                                     Font = new Font("Consolas", 16), BackColor = Color.White,
                                     Text = "The blue comet crossed the quiet sky.\n\nSelect this synthetic sentence for the audio test." };
        text.MouseUp += (sender, args) => {
            if (!String.IsNullOrEmpty(text.SelectedText)) Clipboard.SetText(text.SelectedText);
        };
        window.Controls.Add(text);
        Application.Run(window);
    }
}
