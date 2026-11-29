package app.sight;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.view.View;

/** A connection's quality as 3 bars of rising height: green for 3, orange 2, red 1, grey while measured. */
public class SignalBars extends View {
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF r = new RectF();
    private int bars = -1; // not 0: set(0) must describe it too

    public SignalBars(Context c) {
        super(c);
    }

    /** 0 (unknown) to 3. */
    void set(int bars) {
        if (bars == this.bars) return;
        this.bars = bars;
        setContentDescription(bars == 0 ? "connexion en cours de mesure" : bars == 3 ? "bonne connexion" : bars == 2 ? "connexion moyenne" : "mauvaise connexion");
        invalidate();
    }

    @Override
    protected void onDraw(Canvas c) {
        float w = getWidth(), h = getHeight(), gap = w / 7, bw = (w - 2 * gap) / 3, round = bw / 2;
        int lit = getContext().getColor(bars == 3 ? R.color.voice : bars == 2 ? R.color.fair : R.color.hangup);
        for (int i = 0; i < 3; i++) {
            float x = i * (bw + gap), top = h * (2 - i) / 3f;
            paint.setColor(i < bars ? lit : getContext().getColor(R.color.idle));
            r.set(x, top, x + bw, h);
            c.drawRoundRect(r, round, round, paint);
        }
    }
}
