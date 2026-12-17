package com.halhudhli.falcon;

import android.app.Activity;
import android.app.Application;
import android.content.res.AssetFileDescriptor;
import android.graphics.Color;
import android.graphics.PixelFormat;
import android.graphics.drawable.ColorDrawable;
import android.media.MediaPlayer;
import android.os.Bundle;
import android.util.Log;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;

/**
 * Fixed sky background behind every page: the bundled falcon loop (9s real flapping
 * flight, 1280x720, H.264, silent; owner-approved, last frame returns
 * to the first frame's composition so looping has no jump) played by
 * the platform MediaPlayer (hardware decode,
 * compositor-only cost, no new library) on a SurfaceView placed
 * BEHIND the Slint surface. The Slint surface and window are made
 * translucent and Slint itself paints the poster + identity scrim
 * above the video, so text stays readable in all five identities
 * and the poster shows whenever the video is off or not yet playing.
 *
 * Playback runs while Rust reports the setting on (every page,
 * login included) and the activity is resumed: one surface,
 * never recreated on navigation, content scrolls over it. Only
 * opening the player activity or hiding the app pauses it.
 * The view never takes touches or focus.
 */
public final class HomeBg {
    private static final String TAG = "Falcon";
    private static final String ASSET = "falcon-home-bg.mp4";

    private static Activity mainActivity;
    private static SurfaceView videoView;
    private static MediaPlayer player;
    private static boolean installed;
    private static boolean lifecycleHooked;
    private static boolean desired;      // setting on, every page (from Rust)
    private static boolean resumed = true;
    private static boolean surfaceReady;
    private static boolean prepared;
    private static volatile boolean playing;

    private HomeBg() {}

    /** Called from Rust (any thread) when the setting state changes. */
    public static void setActive(final Activity activity, final boolean active) {
        Log.i(TAG, "sky bg setActive called active=" + active);
        if (activity == null) return;
        activity.runOnUiThread(() -> {
            mainActivity = activity;
            desired = active;
            install(activity);
            apply();
        });
    }

    /** True only while frames are actually being presented. */
    public static boolean isPlaying() {
        return playing;
    }

    private static void install(Activity activity) {
        if (installed) return;
        try {
            Window window = activity.getWindow();
            window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
            window.setFormat(PixelFormat.TRANSLUCENT);
            View decor = window.getDecorView();
            decor.setBackgroundColor(Color.TRANSPARENT);
            ViewGroup content = activity.findViewById(android.R.id.content);
            if (content == null) {
                Log.w(TAG, "sky bg: no content view, poster only");
                return;
            }
            content.setBackgroundColor(Color.TRANSPARENT);

            // NativeActivity renders Slint into the WINDOW surface
            // itself (takeSurface), there is no SurfaceView child
            // (run #237 proved it: content has no surface child).
            // So: window format translucent + transparent decor
            // (above), and the video SurfaceView sits behind the
            // window surface by default, showing through wherever
            // Slint paints transparent (page scrim/poster).
            StringBuilder kids = new StringBuilder();
            for (int i = 0; i < content.getChildCount(); i++) {
                kids.append(content.getChildAt(i).getClass().getSimpleName()).append(' ');
            }
            Log.i(TAG, "sky bg content children: " + kids);

            videoView = new SurfaceView(activity);
            videoView.setZOrderMediaOverlay(false);
            videoView.setClickable(false);
            videoView.setFocusable(false);
            videoView.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
            videoView.setVisibility(View.GONE);
            videoView.getHolder().addCallback(new SurfaceHolder.Callback() {
                @Override public void surfaceCreated(SurfaceHolder holder) {
                    surfaceReady = true;
                    ensurePlayer(activity, holder);
                    apply();
                }
                @Override public void surfaceChanged(SurfaceHolder h, int f, int w, int ht) {}
                @Override public void surfaceDestroyed(SurfaceHolder holder) {
                    surfaceReady = false;
                    pausePlayer("surface destroyed");
                    // Release outright: a paused player reattached
                    // to a new surface logs "playing" but presents
                    // black frames (run #240 screenshot). A fresh
                    // player per activation prepares in ~0.3s while
                    // the poster covers, and cannot error on a dead
                    // surface (run #239).
                    if (player != null) {
                        try { player.release(); } catch (Throwable ignored) {}
                        player = null;
                        prepared = false;
                    }
                }
            });
            // Index 0: behind the Slint surface sibling.
            content.addView(videoView, 0, new ViewGroup.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.MATCH_PARENT));
            hookLifecycle(activity);
            installed = true;
            Log.i(TAG, "sky bg installed (mediaplayer surface behind slint)");
        } catch (Throwable t) {
            // Never break the app for a background: Slint poster stays.
            Log.w(TAG, "sky bg install failed, poster only: " + t);
        }
    }

    private static void hookLifecycle(Activity activity) {
        if (lifecycleHooked) return;
        lifecycleHooked = true;
        Application app = activity.getApplication();
        app.registerActivityLifecycleCallbacks(new Application.ActivityLifecycleCallbacks() {
            @Override public void onActivityPaused(Activity a) {
                if (a == mainActivity) {
                    resumed = false;
                    pausePlayer("activity paused");
                }
            }
            @Override public void onActivityResumed(Activity a) {
                if (a == mainActivity) {
                    resumed = true;
                    apply();
                }
            }
            @Override public void onActivityCreated(Activity a, Bundle b) {}
            @Override public void onActivityStarted(Activity a) {}
            @Override public void onActivityStopped(Activity a) {}
            @Override public void onActivitySaveInstanceState(Activity a, Bundle b) {}
            @Override public void onActivityDestroyed(Activity a) {}
        });
    }

    private static void ensurePlayer(Activity activity, SurfaceHolder holder) {
        try {
            if (player != null) {
                player.setSurface(holder.getSurface());
                return;
            }
            player = new MediaPlayer();
            player.setLooping(true);
            player.setVolume(0f, 0f);
            player.setOnPreparedListener(mp -> {
                // Scaling mode is only valid once prepared
                // (run #238: -38 INVALID_OPERATION in Idle state).
                try {
                    mp.setVideoScalingMode(
                            MediaPlayer.VIDEO_SCALING_MODE_SCALE_TO_FIT_WITH_CROPPING);
                } catch (Throwable ignored) {
                    // Fit-within is an acceptable fallback.
                }
                prepared = true;
                Log.i(TAG, "sky bg prepared");
                apply();
            });
            player.setOnInfoListener((mp, what, extra) -> {
                if (what == MediaPlayer.MEDIA_INFO_VIDEO_RENDERING_START) {
                    playing = true;
                    Log.i(TAG, "sky bg first frame");
                }
                return false;
            });
            player.setOnErrorListener((mp, what, extra) -> {
                // Release and forget: apply()/surfaceCreated will
                // rebuild a fresh player on the next activation
                // instead of staying on the poster forever (#239).
                playing = false;
                prepared = false;
                Log.w(TAG, "sky bg player error what=" + what + " extra=" + extra
                        + ", will rebuild on next activation");
                try { mp.release(); } catch (Throwable ignored) {}
                if (player == mp) player = null;
                return true;
            });
            // Stored (uncompressed) in the APK by build-apk.sh so the
            // asset fd is seekable; if that ever fails, extract once
            // to cache and play the file instead.
            try {
                AssetFileDescriptor afd = activity.getAssets().openFd(ASSET);
                player.setDataSource(afd.getFileDescriptor(),
                        afd.getStartOffset(), afd.getLength());
                afd.close();
            } catch (Throwable fdFailure) {
                Log.w(TAG, "sky bg asset fd failed (" + fdFailure
                        + "), extracting to cache");
                java.io.File out = new java.io.File(activity.getCacheDir(), ASSET);
                try (java.io.InputStream in = activity.getAssets().open(ASSET);
                     java.io.OutputStream os = new java.io.FileOutputStream(out)) {
                    byte[] buf = new byte[65536];
                    int n;
                    while ((n = in.read(buf)) > 0) os.write(buf, 0, n);
                }
                player.setDataSource(out.getAbsolutePath());
            }
            player.setSurface(holder.getSurface());
            player.prepareAsync();
        } catch (Throwable t) {
            playing = false;
            Log.w(TAG, "sky bg player setup failed, poster only: " + t);
        }
    }

    /** Reconcile desired/resumed/prepared/surface into play or pause. */
    private static void apply() {
        if (!installed || videoView == null) return;
        if (desired) {
            if (videoView.getVisibility() != View.VISIBLE) {
                videoView.setVisibility(View.VISIBLE); // surfaceCreated -> apply
            }
            if (surfaceReady && player == null && mainActivity != null) {
                ensurePlayer(mainActivity, videoView.getHolder());
            }
            if (resumed && prepared && surfaceReady && player != null) {
                try {
                    if (!player.isPlaying()) {
                        player.start();
                        Log.i(TAG, "sky bg video playing");
                    }
                    playing = true;
                } catch (Throwable t) {
                    playing = false;
                    Log.w(TAG, "sky bg start failed, poster only: " + t);
                }
            }
        } else {
            pausePlayer("setting off");
            videoView.setVisibility(View.GONE);
        }
    }

    private static void pausePlayer(String why) {
        boolean was = playing;
        playing = false;
        if (player != null) {
            try {
                if (player.isPlaying()) player.pause();
            } catch (Throwable ignored) {
                // Player in a bad state: poster covers the pages.
            }
        }
        if (was) Log.i(TAG, "sky bg paused (" + why + ")");
    }
}
