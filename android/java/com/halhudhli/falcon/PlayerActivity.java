package com.halhudhli.falcon;

import android.app.Activity;
import android.graphics.Color;
import android.media.MediaPlayer;
import android.net.Uri;
import android.os.Bundle;
import android.view.Gravity;
import android.view.View;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.MediaController;
import android.widget.TextView;
import android.widget.Toast;
import android.widget.VideoView;

import java.util.Locale;

/** Thin Android playback shell: real HLS/MP4/audio via the platform player.
 *  Rust owns everything else; this activity only renders the stream. */
public class PlayerActivity extends Activity {
    private static PlayerActivity instance;
    private VideoView video;
    private MediaPlayer audio;
    private TextView status;

    public static void pausePlayback() {
        if (instance == null) return;
        instance.runOnUiThread(() -> {
            if (instance.video != null && instance.video.isPlaying()) instance.video.pause();
            if (instance.audio != null && instance.audio.isPlaying()) instance.audio.pause();
        });
    }

    public static void resumePlayback() {
        if (instance == null) return;
        instance.runOnUiThread(() -> {
            if (instance.video != null) instance.video.start();
            if (instance.audio != null) instance.audio.start();
        });
    }

    public static void stopPlayback() {
        if (instance == null) return;
        instance.runOnUiThread(() -> instance.finish());
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        instance = this;
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        hideSystemUi();

        String url = getIntent().getStringExtra("url");
        String title = getIntent().getStringExtra("title");
        boolean audioOnly = getIntent().getBooleanExtra("audio", false);
        if (url == null) url = "";
        if (title == null) title = "Falcon";

        FrameLayout root = new FrameLayout(this);
        root.setBackgroundColor(Color.rgb(10, 10, 13));

        status = new TextView(this);
        status.setTextColor(Color.rgb(240, 217, 140));
        status.setTextSize(18);
        status.setGravity(Gravity.CENTER);
        status.setText("يُفتح البث…\n" + title);
        root.addView(status, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT));

        if (audioOnly) {
            TextView big = new TextView(this);
            big.setText("🎵\n" + title);
            big.setTextColor(Color.rgb(244, 236, 216));
            big.setTextSize(30);
            big.setGravity(Gravity.CENTER);
            root.addView(big, new FrameLayout.LayoutParams(
                    FrameLayout.LayoutParams.MATCH_PARENT,
                    FrameLayout.LayoutParams.MATCH_PARENT));
            audio = new MediaPlayer();
            try {
                audio.setDataSource(this, Uri.parse(url));
                audio.setOnPreparedListener(mp -> {
                    status.setVisibility(View.GONE);
                    mp.start();
                });
                audio.setOnErrorListener((mp, what, extra) -> {
                    status.setVisibility(View.VISIBLE);
                    status.setText("تعذر تشغيل الصوت — قد يكون المصدر محظورًا مناطقيًا أو معطلًا");
                    return true;
                });
                audio.prepareAsync();
            } catch (Exception e) {
                status.setText("تعذر فتح المصدر الصوتي");
            }
            root.setOnClickListener(v -> {
                if (audio == null) return;
                if (audio.isPlaying()) {
                    audio.pause();
                    Toast.makeText(this, "أُوقف مؤقتًا", Toast.LENGTH_SHORT).show();
                } else {
                    audio.start();
                    Toast.makeText(this, "يُشغَّل", Toast.LENGTH_SHORT).show();
                }
            });
        } else {
            video = new VideoView(this);
            root.addView(video, new FrameLayout.LayoutParams(
                    FrameLayout.LayoutParams.MATCH_PARENT,
                    FrameLayout.LayoutParams.MATCH_PARENT));
            MediaController controller = new MediaController(this);
            controller.setAnchorView(video);
            video.setMediaController(controller);
            video.setVideoURI(Uri.parse(url));
            video.setOnPreparedListener(mp -> {
                status.setVisibility(View.GONE);
                mp.setOnInfoListener((m, what, extra) -> {
                    if (what == MediaPlayer.MEDIA_INFO_BUFFERING_START) {
                        status.setVisibility(View.VISIBLE);
                        status.setText("يُحمَّل…");
                    } else if (what == MediaPlayer.MEDIA_INFO_BUFFERING_END) {
                        status.setVisibility(View.GONE);
                    }
                    return true;
                });
                video.start();
                controller.show(4000);
            });
            video.setOnErrorListener((mp, what, extra) -> {
                status.setVisibility(View.VISIBLE);
                status.setText(String.format(Locale.US,
                        "تعذر تشغيل هذا المصدر (%d/%d)\nقد يكون محظورًا مناطقيًا أو بصيغة لا يدعمها مشغّل الجهاز — يُجرَّب مصدر آخر",
                        what, extra));
                return true;
            });
            video.setOnCompletionListener(mp -> finish());
        }
        setContentView(root);
    }

    private void hideSystemUi() {
        getWindow().getDecorView().setSystemUiVisibility(
                View.SYSTEM_UI_FLAG_FULLSCREEN
                        | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                        | View.SYSTEM_UI_FLAG_LAYOUT_STABLE);
    }

    @Override
    protected void onPause() {
        super.onPause();
        // Keep audio alive in background; pause video when leaving.
        if (video != null && video.isPlaying()) video.pause();
    }

    @Override
    protected void onDestroy() {
        if (instance == this) instance = null;
        if (audio != null) {
            audio.release();
            audio = null;
        }
        if (video != null) video.stopPlayback();
        super.onDestroy();
    }
}
