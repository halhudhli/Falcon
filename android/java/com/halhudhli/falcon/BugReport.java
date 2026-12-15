package com.halhudhli.falcon;

import android.app.Activity;
import android.content.ContentValues;
import android.content.Intent;
import android.graphics.Bitmap;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.provider.MediaStore;
import android.view.PixelCopy;
import android.view.Window;

import java.io.OutputStream;

/** Screenshot of Falcon's own window + share sheet. No permission dialog. */
public final class BugReport {
    private BugReport() {}

    public static void shareText(Activity activity, String text) {
        Intent send = new Intent(Intent.ACTION_SEND);
        send.setType("text/plain");
        send.putExtra(Intent.EXTRA_TEXT, text);
        activity.startActivity(Intent.createChooser(send, "Falcon"));
    }

    public static void requestMediaPermission(Activity activity) {
        if (Build.VERSION.SDK_INT >= 33) {
            activity.requestPermissions(new String[]{
                    "android.permission.READ_MEDIA_VIDEO",
                    "android.permission.READ_MEDIA_AUDIO"}, 7);
        } else if (Build.VERSION.SDK_INT >= 23) {
            activity.requestPermissions(new String[]{
                    "android.permission.READ_EXTERNAL_STORAGE"}, 7);
        }
    }

    public static void captureAndShare(Activity activity) {
        Window window = activity.getWindow();
        android.view.View decor = window.getDecorView();
        int w = Math.max(1, decor.getWidth());
        int h = Math.max(1, decor.getHeight());
        Bitmap bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
        PixelCopy.request(window, bitmap, result -> {
            Uri uri = null;
            if (result == PixelCopy.SUCCESS) {
                try {
                    ContentValues values = new ContentValues();
                    values.put(MediaStore.Images.Media.DISPLAY_NAME,
                            "falcon-bug-" + System.currentTimeMillis() + ".png");
                    values.put(MediaStore.Images.Media.MIME_TYPE, "image/png");
                    values.put(MediaStore.Images.Media.RELATIVE_PATH, "Pictures/Falcon");
                    uri = activity.getContentResolver()
                            .insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values);
                    if (uri != null) {
                        try (OutputStream out = activity.getContentResolver().openOutputStream(uri)) {
                            bitmap.compress(Bitmap.CompressFormat.PNG, 100, out);
                        }
                    }
                } catch (Exception ignored) {
                    uri = null;
                }
            }
            Intent send = new Intent(Intent.ACTION_SEND);
            send.setType(uri != null ? "image/png" : "text/plain");
            send.putExtra(Intent.EXTRA_SUBJECT, "Falcon bug report");
            send.putExtra(Intent.EXTRA_TEXT,
                    "Falcon on " + Build.MANUFACTURER + " " + Build.MODEL
                            + ", Android " + Build.VERSION.RELEASE);
            if (uri != null) {
                send.putExtra(Intent.EXTRA_STREAM, uri);
                send.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            }
            activity.startActivity(Intent.createChooser(send, "Falcon"));
        }, new Handler(Looper.getMainLooper()));
    }
}
