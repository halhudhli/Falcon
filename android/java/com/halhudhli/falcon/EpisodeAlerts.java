package com.halhudhli.falcon;

import android.Manifest;
import android.app.Activity;
import android.app.AlarmManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.SystemClock;
import android.util.Log;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.HashSet;
import java.util.Set;

/**
 * Episode alerts (thin Java, no AndroidX/WorkManager in this build):
 * Rust computes the plan from real addon-meta / TMDB episode dates and
 * hands it here as JSON; AlarmManager fires one inexact alarm per
 * episode at 09:00 Riyadh on release day, plus a 6-hour periodic
 * check that posts anything due whose alarm was missed (device off).
 * Quiet hours 23:00-07:00 Riyadh and a 5/day cap are enforced again
 * here at post time, and a notified set in prefs makes repeats
 * impossible even across reboots and re-scheduling. The plan holds
 * only titles/labels/ids - no keys, no addon URLs, no secrets.
 */
public final class EpisodeAlerts {
    private EpisodeAlerts() {}

    static final String ACTION_EPISODE = "com.halhudhli.falcon.EPISODE_ALERT";
    static final String ACTION_CHECK = "com.halhudhli.falcon.EPISODE_CHECK";
    private static final String PREFS = "falcon_alerts";
    private static final String CHANNEL = "episode_alerts";
    private static final int CODE_CHECK = 1999;
    private static final int CODE_BASE = 2000;
    private static final long CHECK_INTERVAL_MS = 6L * 60 * 60 * 1000;
    private static final int DAILY_CAP = 5;
    private static final long RIYADH_OFFSET_MS = 3L * 60 * 60 * 1000;

    private static SharedPreferences prefs(Context ctx) {
        return ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    /** Replace the whole schedule with a fresh plan from Rust. */
    public static void schedule(Context ctx, String planJson) {
        SharedPreferences p = prefs(ctx);
        cancelAlarms(ctx, p);
        p.edit().putBoolean("enabled", true).putString("plan", planJson).apply();
        int n = armFromPlan(ctx, planJson);
        armPeriodicCheck(ctx);
        Log.i("Falcon", "episode alerts scheduled: " + n);
    }

    /** Re-arm from the stored plan (app start, boot, package replace). */
    public static void rearm(Context ctx) {
        SharedPreferences p = prefs(ctx);
        if (!p.getBoolean("enabled", false)) return;
        String plan = p.getString("plan", "[]");
        cancelAlarms(ctx, p);
        int n = armFromPlan(ctx, plan);
        armPeriodicCheck(ctx);
        Log.i("Falcon", "episode alerts rearmed: " + n);
    }

    /** Master switch off: alarms cancelled, receiver refuses to post.
     *  The notified set is kept so re-enabling never repeats an alert. */
    public static void cancelAll(Context ctx) {
        SharedPreferences p = prefs(ctx);
        cancelAlarms(ctx, p);
        AlarmManager am = (AlarmManager) ctx.getSystemService(Context.ALARM_SERVICE);
        if (am != null) am.cancel(checkIntent(ctx));
        p.edit().putBoolean("enabled", false).apply();
        Log.i("Falcon", "episode alerts cancelled");
    }

    public static void requestPermission(Activity activity) {
        if (Build.VERSION.SDK_INT >= 33
                && activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                        != PackageManager.PERMISSION_GRANTED) {
            activity.requestPermissions(
                    new String[]{Manifest.permission.POST_NOTIFICATIONS}, 4711);
        }
    }

    public static boolean permissionGranted(Context ctx) {
        NotificationManager nm =
                (NotificationManager) ctx.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null || !nm.areNotificationsEnabled()) return false;
        if (Build.VERSION.SDK_INT >= 33) {
            return ctx.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                    == PackageManager.PERMISSION_GRANTED;
        }
        return true;
    }

    private static int armFromPlan(Context ctx, String planJson) {
        AlarmManager am = (AlarmManager) ctx.getSystemService(Context.ALARM_SERVICE);
        if (am == null) return 0;
        int armed = 0;
        StringBuilder codes = new StringBuilder();
        try {
            JSONArray items = new JSONArray(planJson);
            long now = System.currentTimeMillis();
            for (int i = 0; i < items.length(); i++) {
                JSONObject it = items.getJSONObject(i);
                long fireAt = it.optLong("fire_at_ms", 0);
                if (fireAt <= 0) continue;
                int code = CODE_BASE + i;
                Intent intent = episodeIntent(ctx, it);
                PendingIntent pi = PendingIntent.getBroadcast(ctx, code, intent,
                        PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
                // Inexact on purpose: no exact-alarm permission, and a
                // release-day morning alert does not need the minute.
                am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP,
                        Math.max(fireAt, now + 60_000), pi);
                if (codes.length() > 0) codes.append(',');
                codes.append(code);
                armed++;
            }
        } catch (Exception e) {
            Log.w("Falcon", "episode alerts plan parse failed: " + e);
        }
        prefs(ctx).edit().putString("codes", codes.toString()).apply();
        return armed;
    }

    private static void cancelAlarms(Context ctx, SharedPreferences p) {
        AlarmManager am = (AlarmManager) ctx.getSystemService(Context.ALARM_SERVICE);
        if (am == null) return;
        String codes = p.getString("codes", "");
        if (codes == null || codes.isEmpty()) return;
        for (String c : codes.split(",")) {
            try {
                int code = Integer.parseInt(c.trim());
                Intent intent = new Intent(ctx, EpisodeAlertReceiver.class)
                        .setAction(ACTION_EPISODE);
                PendingIntent pi = PendingIntent.getBroadcast(ctx, code, intent,
                        PendingIntent.FLAG_NO_CREATE | PendingIntent.FLAG_IMMUTABLE);
                if (pi != null) {
                    am.cancel(pi);
                    pi.cancel();
                }
            } catch (NumberFormatException ignored) {
            }
        }
        p.edit().putString("codes", "").apply();
    }

    private static void armPeriodicCheck(Context ctx) {
        AlarmManager am = (AlarmManager) ctx.getSystemService(Context.ALARM_SERVICE);
        if (am == null) return;
        am.setInexactRepeating(AlarmManager.ELAPSED_REALTIME_WAKEUP,
                SystemClock.elapsedRealtime() + CHECK_INTERVAL_MS,
                CHECK_INTERVAL_MS, checkIntent(ctx));
    }

    private static PendingIntent checkIntent(Context ctx) {
        Intent intent = new Intent(ctx, EpisodeAlertReceiver.class).setAction(ACTION_CHECK);
        return PendingIntent.getBroadcast(ctx, CODE_CHECK, intent,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    private static Intent episodeIntent(Context ctx, JSONObject it) {
        Intent intent = new Intent(ctx, EpisodeAlertReceiver.class).setAction(ACTION_EPISODE);
        intent.putExtra("key", it.optString("key"));
        intent.putExtra("typ", it.optString("typ"));
        intent.putExtra("id", it.optString("id"));
        intent.putExtra("name", it.optString("name"));
        intent.putExtra("label", it.optString("label"));
        return intent;
    }

    /** Periodic safety net: post anything due that was not notified. */
    static void checkDue(Context ctx) {
        SharedPreferences p = prefs(ctx);
        if (!p.getBoolean("enabled", false)) return;
        try {
            JSONArray items = new JSONArray(p.getString("plan", "[]"));
            long now = System.currentTimeMillis();
            int due = 0;
            for (int i = 0; i < items.length(); i++) {
                JSONObject it = items.getJSONObject(i);
                long fireAt = it.optLong("fire_at_ms", 0);
                // Due within the last two days; older is stale news.
                if (fireAt > 0 && fireAt <= now && now - fireAt <= 2L * 24 * 3600 * 1000) {
                    due++;
                    handleEpisode(ctx, it.optString("key"), it.optString("typ"),
                            it.optString("id"), it.optString("name"),
                            it.optString("label"));
                }
            }
            Log.i("Falcon", "episode alerts periodic check, due=" + due);
        } catch (Exception e) {
            Log.w("Falcon", "episode alerts check failed: " + e);
        }
    }

    /** Post one alert, enforcing enabled/dedup/quiet-hours/daily-cap. */
    static void handleEpisode(Context ctx, String key, String typ, String id,
                              String name, String label) {
        SharedPreferences p = prefs(ctx);
        if (!p.getBoolean("enabled", false) || key == null || key.isEmpty()) return;
        Set<String> notified = new HashSet<>(
                p.getStringSet("notified", new HashSet<>()));
        if (notified.contains(key)) return;
        long now = System.currentTimeMillis();
        if (inQuietHours(now)) {
            defer(ctx, key, typ, id, name, label, nextQuietEnd(now));
            Log.i("Falcon", "episode alert deferred (quiet hours): " + key);
            return;
        }
        long today = riyadhDays(now);
        int count = p.getLong("cap_day", -1) == today ? p.getInt("cap_count", 0) : 0;
        if (count >= DAILY_CAP) {
            defer(ctx, key, typ, id, name, label, riyadhTime(today + 1, 9));
            Log.i("Falcon", "episode alert deferred (daily cap): " + key);
            return;
        }
        if (!permissionGranted(ctx)) {
            // Not marked notified: a later check can still deliver it
            // once the owner grants the permission.
            Log.i("Falcon", "episode alert held (no permission): " + key);
            return;
        }
        post(ctx, key, typ, id, name, label);
        notified.add(key);
        // Keep the dedup set bounded; episode keys are small.
        if (notified.size() > 500) notified = new HashSet<>(notified);
        p.edit().putStringSet("notified", notified)
                .putLong("cap_day", today).putInt("cap_count", count + 1).apply();
        Log.i("Falcon", "episode alert posted: " + key);
    }

    private static void defer(Context ctx, String key, String typ, String id,
                              String name, String label, long fireAt) {
        AlarmManager am = (AlarmManager) ctx.getSystemService(Context.ALARM_SERVICE);
        if (am == null) return;
        Intent intent = new Intent(ctx, EpisodeAlertReceiver.class)
                .setAction(ACTION_EPISODE);
        intent.putExtra("key", key);
        intent.putExtra("typ", typ);
        intent.putExtra("id", id);
        intent.putExtra("name", name);
        intent.putExtra("label", label);
        int code = 100_000 + (key.hashCode() & 0x3fffffff) % 100_000;
        PendingIntent pi = PendingIntent.getBroadcast(ctx, code, intent,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, fireAt, pi);
    }

    private static void post(Context ctx, String key, String typ, String id,
                             String name, String label) {
        NotificationManager nm =
                (NotificationManager) ctx.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null) return;
        NotificationChannel channel = new NotificationChannel(
                CHANNEL, "تنبيهات الحلقات", NotificationManager.IMPORTANCE_DEFAULT);
        channel.setDescription("تُرسل عند صدور حلقة جديدة لعمل متابَع");
        nm.createNotificationChannel(channel);

        Intent open = new Intent();
        open.setClassName(ctx.getPackageName(), "android.app.NativeActivity");
        open.setFlags(Intent.FLAG_ACTIVITY_NEW_TASK
                | Intent.FLAG_ACTIVITY_CLEAR_TOP
                | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        open.putExtra("open_typ", typ);
        open.putExtra("open_id", id);
        PendingIntent content = PendingIntent.getActivity(ctx,
                key.hashCode() & 0x3fffffff, open,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);

        int icon = ctx.getResources().getIdentifier(
                "ic_launcher", "mipmap", ctx.getPackageName());
        if (icon == 0) icon = android.R.drawable.ic_dialog_info;
        String text = "صدرت حلقة جديدة: " + label;
        Notification notification = new Notification.Builder(ctx, CHANNEL)
                .setSmallIcon(icon)
                .setContentTitle(name)
                .setContentText(text)
                .setStyle(new Notification.BigTextStyle().bigText(text))
                .setContentIntent(content)
                .setAutoCancel(true)
                .setCategory(Notification.CATEGORY_REMINDER)
                .build();
        nm.notify(key.hashCode() & 0x3fffffff, notification);
    }

    // Riyadh is UTC+3 with no DST, matching the Rust side.
    static long riyadhDays(long epochMs) {
        return Math.floorDiv(epochMs + RIYADH_OFFSET_MS, 24L * 3600 * 1000);
    }

    static boolean inQuietHours(long epochMs) {
        long hour = Math.floorMod(
                Math.floorDiv(epochMs + RIYADH_OFFSET_MS, 3600_000L), 24);
        return hour >= 23 || hour < 7;
    }

    /** Epoch ms of a Riyadh civil day at the given Riyadh hour. */
    static long riyadhTime(long days, int hour) {
        return days * 24L * 3600 * 1000 - RIYADH_OFFSET_MS + hour * 3600_000L;
    }

    private static long nextQuietEnd(long now) {
        long today = riyadhDays(now);
        long endToday = riyadhTime(today, 7);
        return endToday > now ? endToday : riyadhTime(today + 1, 7);
    }
}
