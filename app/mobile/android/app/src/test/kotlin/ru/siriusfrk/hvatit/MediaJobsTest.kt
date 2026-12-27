package ru.siriusfrk.hvatit

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Test

class MediaJobsTest {
    @Test
    fun theTwoIdsTakeTurns() {
        assertEquals(MediaJobs.SECOND, MediaJobs.other(MediaJobs.FIRST))
        assertEquals(MediaJobs.FIRST, MediaJobs.other(MediaJobs.SECOND))
        assertNotEquals(MediaJobs.FIRST, MediaJobs.SECOND)
        // Outside WorkManager's id range.
        MediaJobs.IDS.forEach { assert(it < App.WORK_JOB_ID_FIRST || it > App.WORK_JOB_ID_LAST) }
    }

    @Test
    fun aPendingJobIsNeverScheduledAgain() {
        // A process started for the job finds it pending: scheduling it again would cancel it before it is bound.
        assertNull(MediaJobs.toArm(setOf(MediaJobs.FIRST)))
        assertNull(MediaJobs.toArm(setOf(MediaJobs.SECOND)))
        assertNull(MediaJobs.toArm(setOf(MediaJobs.FIRST, MediaJobs.SECOND)))
        assertEquals(MediaJobs.FIRST, MediaJobs.toArm(emptySet()))
        assertEquals(MediaJobs.FIRST, MediaJobs.toArm(setOf(123_456)))
    }

    @Test
    fun afterAPassTheOtherIdWaitsUnlessItIsMidPass() {
        assertEquals(MediaJobs.AfterPass.ARM_OTHER, MediaJobs.afterPass(otherRunning = false))
        assertEquals(MediaJobs.AfterPass.REARM_SELF, MediaJobs.afterPass(otherRunning = true))
    }
}
