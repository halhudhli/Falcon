package com.halhudhli.falcon;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;

/** Copy/share helpers for diagnostics text. No secrets ever pass here:
 *  Rust redacts URLs to host-only before building the report. */
public final class ShareUtil {
    private ShareUtil() {}

    public static void copy(Context context, String label, String text) {
        try {
            ClipboardManager cm = (ClipboardManager)
                    context.getSystemService(Context.CLIPBOARD_SERVICE);
            if (cm != null) {
                cm.setPrimaryClip(ClipData.newPlainText(label, text));
            }
        } catch (Throwable ignored) {
        }
    }

    /** Download via system DownloadManager. text = title + "\n" + headers. */
    public static void download(Context context, String url, String text) {
        try {
            String[] lines = text.split("\n", 2);
            String title = lines.length > 0 ? lines[0] : "Falcon";
            android.app.DownloadManager dm = (android.app.DownloadManager)
                    context.getSystemService(Context.DOWNLOAD_SERVICE);
            if (dm == null) return;
            android.app.DownloadManager.Request req =
                    new android.app.DownloadManager.Request(android.net.Uri.parse(url));
            req.setTitle(title);
            req.setNotificationVisibility(
                    android.app.DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED);
            req.setDestinationInExternalPublicDir(
                    android.os.Environment.DIRECTORY_DOWNLOADS,
                    title.replaceAll("[^\\p{L}\\p{N} ._-]", "_") + ".mp4");
            if (lines.length > 1) {
                for (String h : lines[1].split("\n")) {
                    int i = h.indexOf(':');
                    if (i > 0) req.addRequestHeader(h.substring(0, i).trim(), h.substring(i + 1).trim());
                }
            }
            dm.enqueue(req);
            android.widget.Toast.makeText(context, "بدأ التنزيل", android.widget.Toast.LENGTH_SHORT).show();
        } catch (Throwable t) {
            try {
                android.widget.Toast.makeText(context, "تعذّر التنزيل", android.widget.Toast.LENGTH_SHORT).show();
            } catch (Throwable ignored) {
            }
        }
    }

    public static void share(Context context, String title, String text) {
        try {
            Intent send = new Intent(Intent.ACTION_SEND);
            send.setType("text/plain");
            send.putExtra(Intent.EXTRA_SUBJECT, title);
            send.putExtra(Intent.EXTRA_TEXT, text);
            Intent chooser = Intent.createChooser(send, title);
            chooser.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            context.startActivity(chooser);
        } catch (Throwable ignored) {
        }
    }
}
