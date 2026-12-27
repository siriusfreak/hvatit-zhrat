package ru.siriusfrk.hvatit

/**
 * The two JobScheduler ids of the MediaStore job (`auto` flavor, MediaScanJobService) and which one to arm when.
 * Pure rules (JVM-tested); the ids are outside WorkManager's range ([App.WORK_JOB_ID_FIRST]…).
 *
 * Scheduling an id that is pending replaces the job, and stops it if it runs: so an id is only ever scheduled while
 * no job of it is pending, and a running job arms the *other* id for the pictures that arrive during its pass.
 */
object MediaJobs {
    const val FIRST = App.MEDIA_JOB_ID
    const val SECOND = App.MEDIA_JOB_ID_ALT
    val IDS = listOf(FIRST, SECOND)

    fun other(id: Int): Int = if (id == FIRST) SECOND else FIRST

    /** Process start, boot, `bg.schedule`: the first id, unless a job of either id is pending (or running). */
    fun toArm(pending: Set<Int>): Int? = if (pending.any { it in IDS }) null else FIRST

    enum class AfterPass {
        /** Arm the other id unless it is pending: the usual case. */
        ARM_OTHER,

        /**
         * The other id is running a pass right now (it started during this one and waited for it), so nothing is
         * waiting for the pictures that arrive after its scan: this job's own id waits for them.
         */
        REARM_SELF,
    }

    fun afterPass(otherRunning: Boolean): AfterPass = if (otherRunning) AfterPass.REARM_SELF else AfterPass.ARM_OTHER
}
