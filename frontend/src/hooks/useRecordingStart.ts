import { useEffect, useCallback, useRef } from 'react';
import { checkActiveTranscriptionModelReady } from '@/lib/ipc/transcript';
import { useTranscripts } from '@/contexts/TranscriptContext';
import { useSidebar } from '@/components/Sidebar/SidebarProvider';
import { useConfig } from '@/contexts/ConfigContext';
import { useRecordingState, RecordingStatus } from '@/contexts/RecordingStateContext';
import { recordingService } from '@/services/recordingService';
import { loadDiarizationSettings } from '@/lib/diarization';
import Analytics from '@/lib/analytics';
import { showRecordingNotification } from '@/lib/recordingNotification';
import { formatRecordingStartError } from '@/lib/recording-start-error';
import { toast } from 'sonner';

interface UseRecordingStartReturn {
  handleRecordingStart: () => Promise<void>;
}

/** Where a start request came from; also the analytics location label. */
type StartSource = 'home_page' | 'sidebar_auto' | 'sidebar_direct';

/** The backend's reply to a start while a recording is already running. */
export const DUPLICATE_START_MESSAGE = 'Recording already in progress';

export function isDuplicateStartError(error: unknown): boolean {
  const message = error instanceof Error ? error.message : String(error);
  return message.includes(DUPLICATE_START_MESSAGE);
}

/**
 * Custom hook for managing recording start lifecycle.
 * Handles manual start (button click), auto-start (navigation via the
 * sessionStorage flag) and direct start (sidebar/tray window event).
 *
 * All three paths share one in-flight guard, so a burst of start requests
 * sends a single start command to the backend (recording-start spec).
 */
export function useRecordingStart(
  isRecording: boolean,
  setIsRecording: (value: boolean) => void,
  showModal?: (name: 'modelSelector', message?: string) => void
): UseRecordingStartReturn {
  // A ref, not state: two clicks can land before React re-renders.
  const startingRef = useRef(false);

  const { clearTranscripts, setMeetingTitle } = useTranscripts();
  const { setIsMeetingActive } = useSidebar();
  const { selectedDevices } = useConfig();
  const { setStatus } = useRecordingState();

  // Generate meeting title with timestamp
  const generateMeetingTitle = useCallback(() => {
    const now = new Date();
    const year = now.getFullYear();
    const month = String(now.getMonth() + 1).padStart(2, '0');
    const day = String(now.getDate()).padStart(2, '0');
    const hours = String(now.getHours()).padStart(2, '0');
    const minutes = String(now.getMinutes()).padStart(2, '0');
    return `Meeting ${year}-${month}-${day}_${hours}-${minutes}`;
  }, []);

  // Check if the active transcription provider's model is ready
  const checkActiveModelReady = useCallback(async (): Promise<{ ready: boolean; downloading: boolean }> => {
    try {
      const status = await checkActiveTranscriptionModelReady();
      return { ready: status.ready, downloading: status.downloading };
    } catch (error) {
      console.error('Failed to check transcription model status:', error);
      return { ready: false, downloading: false };
    }
  }, []);

  const runStart = useCallback(async (source: StartSource) => {
    if (startingRef.current) {
      console.log(`Start already in flight, ignoring start from ${source}`);
      return;
    }
    startingRef.current = true;
    // Before any await, so the start control turns busy on the click itself.
    setStatus(RecordingStatus.STARTING, 'Initializing recording...');

    try {
      const modelStatus = await checkActiveModelReady();
      if (!modelStatus.ready) {
        if (modelStatus.downloading) {
          toast.info('Model download in progress', {
            description: 'Please wait for the transcription model to finish downloading before recording.',
            duration: 5000,
          });
          Analytics.trackButtonClick('start_recording_blocked_downloading', source);
        } else {
          toast.error('Transcription model not ready', {
            description: 'Please download a transcription model before recording.',
            duration: 5000,
          });
          showModal?.('modelSelector', 'Transcription model setup required');
          Analytics.trackButtonClick('start_recording_blocked_missing', source);
        }
        setStatus(RecordingStatus.IDLE);
        return;
      }

      const meetingTitle = generateMeetingTitle();
      setMeetingTitle(meetingTitle);

      console.log(`Starting backend recording (${source}) with meeting:`, meetingTitle);
      const diarizationSettings = loadDiarizationSettings();
      await recordingService.startRecordingWithDevices(
        selectedDevices?.micDevice || null,
        selectedDevices?.systemDevice || null,
        meetingTitle,
        diarizationSettings.enabled ? diarizationSettings.diarizationMode : "off",
        diarizationSettings.maxSpeakers > 0 ? diarizationSettings.maxSpeakers : null
      );
      console.log('Backend recording started successfully');

      // Note: RECORDING status will be set by RecordingStateContext event listener
      setIsRecording(true);
      clearTranscripts(); // Clear previous transcripts when starting new recording
      setIsMeetingActive(true);
      Analytics.trackButtonClick('start_recording', source);

      await showRecordingNotification();
    } catch (error) {
      if (isDuplicateStartError(error)) {
        // The backend is already recording; the state poll keeps the UI in sync.
        console.log(`Duplicate start from ${source} ignored: recording already in progress`);
        return;
      }
      console.error(`Failed to start recording (${source}):`, error);
      setStatus(RecordingStatus.ERROR, error instanceof Error ? error.message : 'Failed to start recording');
      setIsRecording(false);
      Analytics.trackButtonClick('start_recording_error', source);
      // RecordingControls shows device-specific errors for the button path.
      if (source === 'home_page') throw error;
      alert(formatRecordingStartError(error));
    } finally {
      startingRef.current = false;
    }
  }, [generateMeetingTitle, setMeetingTitle, setIsRecording, clearTranscripts, setIsMeetingActive, checkActiveModelReady, selectedDevices, showModal, setStatus]);

  // Handle manual recording start (from button click)
  const handleRecordingStart = useCallback(() => runStart('home_page'), [runStart]);

  // Check for autoStartRecording flag and start recording automatically
  useEffect(() => {
    if (typeof window === 'undefined' || isRecording) return;
    if (sessionStorage.getItem('autoStartRecording') !== 'true') return;
    sessionStorage.removeItem('autoStartRecording'); // Clear the flag
    console.log('Auto-starting recording from navigation...');
    void runStart('sidebar_auto');
  }, [isRecording, runStart]);

  // Listen for direct recording trigger from sidebar/tray when already on home page
  useEffect(() => {
    const handleDirectStart = () => {
      if (isRecording) {
        console.log('Recording already in progress, ignoring direct start event');
        return;
      }
      void runStart('sidebar_direct');
    };

    window.addEventListener('start-recording-from-sidebar', handleDirectStart);
    return () => {
      window.removeEventListener('start-recording-from-sidebar', handleDirectStart);
    };
  }, [isRecording, runStart]);

  return { handleRecordingStart };
}
