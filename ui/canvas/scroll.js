// Whether an element from target up to (not including) stop can still scroll by (dx, dy).
export function canScroll(target, dx, dy, stop) {
    for (let el = target instanceof Element ? target : target?.parentElement; el && el !== stop; el = el.parentElement) {
        const s = getComputedStyle(el);
        if (dy && /auto|scroll/.test(s.overflowY) && (dy < 0 ? el.scrollTop > 0 : el.scrollTop + el.clientHeight < el.scrollHeight - 1)) return true;
        if (dx && /auto|scroll/.test(s.overflowX) && (dx < 0 ? el.scrollLeft > 0 : el.scrollLeft + el.clientWidth < el.scrollWidth - 1)) return true;
    }
    return false;
}

// One wheel gesture has one owner: a nested list that can scroll keeps the whole gesture (momentum
// included) until the wheel rests for 140ms, so reaching its end never yanks the canvas.
export function wheelOwner(stop) {
    let owner = null, rest = 0;
    return (e, dx, dy) => {
        clearTimeout(rest);
        rest = setTimeout(() => { owner = null; }, 140);
        return owner ??= canScroll(e.target, dx, dy, stop) ? "native" : "canvas";
    };
}
