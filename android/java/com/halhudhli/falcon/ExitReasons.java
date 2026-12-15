package com.halhudhli.falcon;

import android.app.ActivityManager;
import android.app.ApplicationExitInfo;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.os.Build;

import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.List;
import java.util.Locale;

/**
 * Why the previous Falcon process ended, via
 * ActivityManager.getHistoricalProcessExitReasons (API 30+; own package,
 * no permission needed). Returns "" when unavailable or no record, else
 * "abnormal\n<arabic text>" or "normal\n<arabic text>" so Rust can decide
 * whether to open the diagnostics page on launch. The text carries no
 * secrets: description/trace lines mentioning keys/tokens are dropped.
 */
public final class ExitReasons {
    private ExitReasons() {}

    public static String lastExit(Context context) {
        if (context == null || Build.VERSION.SDK_INT < 30) return "";
        try {
            ActivityManager am = (ActivityManager)
                    context.getSystemService(Context.ACTIVITY_SERVICE);
            if (am == null) return "";
            List<ApplicationExitInfo> list = am.getHistoricalProcessExitReasons(
                    context.getPackageName(), 0, 1);
            if (list == null || list.isEmpty()) return "";
            ApplicationExitInfo info = list.get(0);
            int reason = info.getReason();
            boolean abnormal;
            String kind;
            // ApplicationExitInfo.REASON_* values, spelled as ints so this
            // compiles against any platform jar.
            switch (reason) {
                case 5:  kind = "انهيار أصلي (كود native)"; abnormal = true; break;
                case 4:  kind = "انهيار التطبيق"; abnormal = true; break;
                case 6:  kind = "عدم استجابة (ANR)"; abnormal = true; break;
                case 3:  kind = "أُنهي لنقص الذاكرة"; abnormal = true; break;
                case 2:  kind = "أُنهي بإشارة نظام (" + info.getStatus() + ")";
                         abnormal = true; break;
                case 7:  kind = "فشل التهيئة عند الإقلاع"; abnormal = true; break;
                case 9:  kind = "استهلاك موارد مفرط"; abnormal = true; break;
                case 1:  kind = "خروج طبيعي"; abnormal = false; break;
                case 10: kind = "أُغلق بطلب المستخدم"; abnormal = false; break;
                case 11: kind = "أُوقف من المستخدم أو النظام"; abnormal = false; break;
                case 8:  kind = "تغيّرت الصلاحيات"; abnormal = false; break;
                case 12: kind = "ماتت عملية معتمدة عليه"; abnormal = false; break;
                case 13: kind = "سبب آخر مسجل من النظام"; abnormal = false; break;
                default: kind = "سبب غير معروف (" + reason + ")"; abnormal = false; break;
            }
            StringBuilder sb = new StringBuilder();
            sb.append(abnormal ? "abnormal\n" : "normal\n");
            sb.append("آخر إغلاق: ").append(kind);
            long ts = info.getTimestamp();
            if (ts > 0) {
                sb.append("\nالوقت: ").append(new SimpleDateFormat(
                        "yyyy-MM-dd HH:mm:ss", Locale.US).format(new Date(ts)));
            }
            String desc = scrub(info.getDescription());
            if (!desc.isEmpty()) {
                sb.append("\nوصف النظام: ").append(truncate(desc, 300));
            }
            long rss = info.getRss();
            if (rss > 0) {
                sb.append("\nالذاكرة عند الإغلاق: ").append(rss / 1024).append(" ميغابايت");
            }
            String trace = scrub(readTrace(info));
            if (!trace.isEmpty()) {
                sb.append("\nأثر مختصر:\n").append(truncate(trace, 1500));
            }
            return sb.toString();
        } catch (Exception e) {
            return "";
        }
    }

    /** Diagnostics helper: copy text to the clipboard. True on success. */
    public static boolean copyText(Context context, String text) {
        if (context == null || text == null) return false;
        try {
            ClipboardManager cm = (ClipboardManager)
                    context.getSystemService(Context.CLIPBOARD_SERVICE);
            if (cm == null) return false;
            cm.setPrimaryClip(ClipData.newPlainText("Falcon", text));
            return true;
        } catch (Exception e) {
            return false;
        }
    }

    private static String readTrace(ApplicationExitInfo info) {
        try (InputStream in = info.getTraceInputStream()) {
            if (in == null) return "";
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            byte[] buf = new byte[1024];
            int n;
            while (out.size() < 4096 && (n = in.read(buf)) > 0) {
                out.write(buf, 0, Math.min(n, 4096 - out.size()));
            }
            return new String(out.toByteArray(), StandardCharsets.UTF_8).trim();
        } catch (Exception e) {
            return "";
        }
    }

    /** Drops any line that could carry a secret; stack frames never need one. */
    private static String scrub(String text) {
        if (text == null) return "";
        StringBuilder sb = new StringBuilder();
        for (String line : text.split("\n")) {
            String low = line.toLowerCase(Locale.US);
            if (low.contains("key") || low.contains("token")
                    || low.contains("password") || low.contains("authorization")
                    || low.contains("secret")) {
                continue;
            }
            if (sb.length() > 0) sb.append('\n');
            sb.append(line.trim());
        }
        return sb.toString().trim();
    }

    private static String truncate(String text, int max) {
        return text.length() <= max ? text : text.substring(0, max) + "…";
    }
}
