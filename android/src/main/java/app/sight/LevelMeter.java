package app.sight;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.util.AttributeSet;
import android.view.View;

/** Mic level on a -60..0 dB bar (same scale as the terminal client); the white tick is the voice threshold. */
public class LevelMeter extends View {
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF r = new RectF();
    private final float tick = getResources().getDisplayMetrics().density * 1.5f;
    private float level, threshold = 0.01f;
    private boolean talking;

    public LevelMeter(Context c, AttributeSet a) {
        super(c, a);
        setContentDescription("Niveau du micro");
    }

    static float pos(float rms) {
        double db = 20 * Math.log10(Math.max(rms, 1e-6f));
        return (float) Math.max(0, Math.min(1, (db + 60) / 60));
    }

    void show(float rms, float threshold, boolean talking) {
        level = Math.max(pos(rms), level * 0.85f); // jumps up, falls back smoothly
        this.threshold = threshold;
        this.talking = talking;
        invalidate();
    }

    void idle(float threshold) {
        level = 0;
        show(0, threshold, false);
    }

    @Override
    protected void onDraw(Canvas c) {
        float w = getWidth(), h = getHeight(), round = h / 2;
        paint.setColor(getContext().getColor(R.color.line));
        r.set(0, 0, w, h);
        c.drawRoundRect(r, round, round, paint);
        if (level > 0) {
            paint.setColor(getContext().getColor(talking ? R.color.voice : R.color.idle));
            r.set(0, 0, Math.max(h, level * w), h);
            c.drawRoundRect(r, round, round, paint);
        }
        float x = Math.max(tick, Math.min(w - tick, pos(threshold) * w));
        paint.setColor(getContext().getColor(R.color.text)); // white would vanish on the light theme's track
        r.set(x - tick, 0, x + tick, h);
        c.drawRoundRect(r, tick, tick, paint);
    }
}
