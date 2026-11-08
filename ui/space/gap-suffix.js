// ", <feeder> feeder failed" only when the reason is adapter_unavailable and feeder is set.
function feederFailedSuffix(gap) {
    return gap?.reason === "adapter_unavailable" && gap.feeder ? `, ${gap.feeder} feeder failed` : "";
}
